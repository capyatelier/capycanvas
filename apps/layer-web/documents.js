import {createDialogHost,createProgressDialog,hasModalDialog} from './dialog-host.js';
import {createPageKit} from './page-kit.js';
import {createFileHandleStore,writeDocumentFile} from './file-handles.js';
import { liveCopy, bindCopy } from './localization.js';
import {createDrawingTabs} from './drawing-tabs.js';
import {createDocumentRecovery} from './document-recovery.js';
import {chooseDocumentColor} from './document-color.js';
import {createProof} from './proof.js';
import {latinKey} from './text-input.js';
import {chooseExport,chooseSourceProfile,localizeProfileLibraries} from './export-controls.js';

export const exportFormats={
  Exr:["exr","image/x-exr"],
  PngHdr:["png","image/png"],PngHdrMapped:["png","image/png"],
  JpegHdr:["jpg","image/jpeg"],JpegHdrMapped:["jpg","image/jpeg"],
  AvifHdr:["avif","image/avif"],AvifHdrMapped:["avif","image/avif"],
  Png:["png","image/png"],Tiff:["tif","image/tiff"],Jpeg:["jpg","image/jpeg"],
  Webp:["webp","image/webp"],
};
import {createImageImport} from './image-import.js';
import {createNewDrawing, screenInfo} from './new-drawing.js';
// Browser file transport; document checkpoints, stale-edit guards and unsaved
// decisions stay in UiSession. File handles never enter a project or localStorage.
export function createDocuments({app,bootstrap,delivery,state,canvas,canvasReady,dispatch,applyChange,wake,element,button,icon,dropdown,numberField,message,gpuOperation,rasterWorker,resumeCanvas,contentChanged,refreshInputContext,showMenu}) {
  const common=bootstrap.common,exportCopy=liveCopy(app,"export_copy");
  const formatLabels=()=>({Exr:exportCopy.format_exr,PngHdr:exportCopy.format_pq,PngHdrMapped:exportCopy.format_pq_clipped,
    JpegHdr:exportCopy.format_jpeg_hdr,JpegHdrMapped:exportCopy.format_jpeg_hdr,AvifHdr:exportCopy.format_avif_hdr,AvifHdrMapped:exportCopy.format_avif_hdr,
    Png:exportCopy.format_png,Tiff:exportCopy.format_tiff,Jpeg:exportCopy.format_jpeg,Webp:exportCopy.format_webp});
  const deliveryMessage=(type,values)=>app.document_delivery_message({type,...values});
  const deliveryFailure=(type,values)=>({document_host_error:{type:"delivery",reason:{type,...values}}});
  const transportFailure=reason=>({document_host_error:{type:"transport",reason}});
  const active=new Set(),handles=new Map(),sources=new Map();
  let closing=false,changing=false,batching=false;
  let nativeKey=null,nativePending=null,keyboardPaste=false;
  const nativeDeliveries=new Map();
  const editing=target=>!!target?.closest?.('input,select,textarea,[contenteditable]:not([contenteditable=false])');
  function finishNativePaste(files=[]){
    const pending=nativePending;nativePending=null;
    if(pending){clearTimeout(pending.timer);pending.resolve(files);}
  }
  const cancelNativePaste=()=>finishNativePaste();
  function nativeDelivery(id){
    if(nativeDeliveries.has(id))return nativeDeliveries.get(id);
    const promise=new Promise(resolve=>{nativePending={id,resolve,timer:setTimeout(cancelNativePaste,1000)};});
    nativeDeliveries.set(id,promise);return promise;
  }
  function allowNativePaste(){
    if(!nativeKey)return false;
    const request=app.state().requests.find(request=>!nativeKey.has(request.id)&&request.kind.type==='document'&&request.kind.request.type==='paste');
    if(!request)return false;
    nativeDelivery(request.id);return true;
  }
  window.addEventListener('blur',cancelNativePaste);
  window.addEventListener('pagehide',cancelNativePaste);
  document.addEventListener('paste',event=>{
    refreshInputContext?.();
    if(event.defaultPrevented||editing(event.target)||editing(document.activeElement)||(hasModalDialog()||document.querySelector('details[open]'))||document.querySelector(':popover-open:not(.hover-tooltip)')){finishNativePaste();return;}
    const files=[...event.clipboardData?.files??[]];
    if(nativePending){
      const current=app.state().requests.some(request=>request.id===nativePending.id);
      event.preventDefault();finishNativePaste(current?files:[]);return;
    }
    if(keyboardPaste||active.size||changing||closing||batching||!files.length)return;
    const before=new Set(app.state().requests.map(request=>request.id));
    const change=app.native_paste_input();
    const request=app.state().requests.find(request=>!before.has(request.id)&&request.kind.type==='document'&&request.kind.request.type==='paste');
    if(request){nativeDeliveries.set(request.id,Promise.resolve(files));event.preventDefault();applyChange(change);}
  });
  const images=createImageImport({app,canvas,applyChange,wake,element,button,icon,message,gpuOperation,
    openClipboard,openFiles,interpret:interpretation=>chooseSourceProfile({app,dialog,element,button,icon,dropdown,interpretation})});
  const pruneHandles=()=>{const tabs=app.document_tabs(0).tabs,live=new Set(tabs.flatMap(t=>[t.uri,t.export_uri])),ids=new Set(tabs.map(t=>String(t.id)));for(const key of handles.keys())if(!live.has(key))handles.delete(key);for(const id of sources.keys())if(!ids.has(id))sources.delete(id);};
  const location=(name,handle)=>{const uri=`browser:${crypto.randomUUID()}`;if(handle)handles.set(uri,handle);return{uri,name};};
  const openDialogs=new Set();
  const kit=createPageKit({element,icon});
  const dialog=(title,build,intent)=>new Promise(resolve=>{
    const root=element("dialog","document-dialog"),form=element("form");
    const header=element("header","dialog-header"),caption=element("h2","",title);header.append(caption);
    form.method="dialog";openDialogs.add(form);root.append(header,form);document.body.append(root);
    let result=null,shell,body;root.addEventListener("close",()=>{shell.dispose();body?.dispose();openDialogs.delete(form);root.remove();resolve(result);},{once:true});
    const finish=value=>{result=value;shell.hide();};
    const controls=build(form,finish,{header,caption,layout:()=>shell?.layout(),dismiss:()=>shell?.dismiss()});
    const footer=controls.footer??form.querySelector('footer');body=kit.body(form);root.append(body.root);if(footer)root.append(footer);
    shell=createDialogHost({app,dialog:root,header,icon,copy:common,onCancel:()=>finish(null),...controls});shell.present(intent);
  });
  const cancel=(footer,finish)=>{const control=button(()=>common.cancel,()=>finish(null));footer.append(control);return control;};
  const proof=createProof({app,dialog,element,button,icon,dropdown,applyChange,wake,dispatch,contentChanged});
  const clipMime="web application/x-capycanvas-clip",customClip=!!globalThis.ClipboardItem?.supports?.(clipMime);
  const clipboardRead=()=>{
    if(!navigator.clipboard?.read)throw deliveryFailure("clipboard_unavailable");
    return navigator.clipboard.read();
  };
  // Called synchronously from the key or click task: browsers accept a
  // clipboard write only there, so its ClipboardItem waits on the capture.
  async function copyClip(id) {
    const task=app.capture_clip(id),nonce=crypto.randomUUID();
    let deliver,fail;
    const png=new Promise((resolve,reject)=>{deliver=resolve;fail=reject;});
    const items={"image/png":png};
    if(customClip)items[clipMime]=png.then(()=>new Blob([nonce],{type:clipMime.slice(4)}));
    for(const pending of Object.values(items))pending.catch(()=>{});
    let written=null;
    try{written=navigator.clipboard?.write&&globalThis.ClipboardItem?navigator.clipboard.write([new ClipboardItem(items)]):null;}
    catch(error){written=Promise.reject(error);}
    const writeError=written?written.then(()=>null,error=>error):Promise.resolve(new Error("this browser has no clipboard writer"));
    let control,progress,clip,cancelling=false;
    const retire=()=>control?.cancel();
    window.addEventListener("pagehide",retire);
    const caption=()=>cancelling?delivery.cancelling:app.document_request_title(id)??"";
    try {
      control=app.capture_control();
      if(task.large()){
        progress=createProgressDialog({app,element,button,icon,intent:delivery.progress_dialog,title:caption,
          onCancel:()=>{control.cancel();cancelling=true;bindCopy(progress.title,caption);}});
      }
      clip=await gpuOperation(()=>task.run(control,nonce));
      if(control.cancelled())throw new DOMException("Copy cancelled","AbortError");
      deliver(new Blob([clip.png()],{type:"image/png"}));
      const failure=await writeError;
      if(control.cancelled())throw new DOMException("Copy cancelled","AbortError");
      if(failure)throw deliveryFailure("clipboard_unavailable");
      app.adopt_clip(clip);clip=null;
      applyChange(app.finish_document(id,true));
    } catch(error) {
      fail(error);
      if(control?.cancelled())throw new DOMException("Copy cancelled","AbortError");
      throw error;
    } finally {window.removeEventListener("pagehide",retire);clip?.free();progress?.remove();control?.free();}
  }
  // This window's copy when the system clipboard still holds it.
  async function ownedClipboard(){
    const nonce=app.clip_nonce();
    if(!nonce)return {own:false};
    if(!customClip)return {own:false};
    const items=await clipboardRead();
    for(const item of items)if(item.types.includes(clipMime)) {
      try {const data=await item.getType(clipMime);if(data.size<=256&&await data.text()===nonce)return {own:true,nonce};} catch {}
    }
    return {own:false,items};
  }
  async function clipboardImage(read) {
    const items=read??await clipboardRead();
    const formats=app.photo_formats(),preferred=formats.flatMap(f=>f.mime_types.flatMap(m=>[`web ${m}`,m]));
    const files=[];
    for(const item of items) {
      const types=preferred.filter(type=>item.types.includes(type));if(!types.length)continue;
      files.push(types.map(type=>async()=>{
        const blob=await item.getType(type),mime=type.replace(/^web /,"");
        if(blob.size>512*1024*1024)throw deliveryFailure("clipboard_too_large");
        const extension=formats.find(f=>f.mime_types.includes(mime)).extensions[0];
        return new File([blob],deliveryMessage("pasted_image",{extension}),{type:mime});
      }));
    }
    if(!items.length)throw deliveryFailure("clipboard_empty");
    if(!files.length)throw deliveryFailure("clipboard_formats",{formats:formats.map(f=>f.name).join(", ")});
    return files;
  }
  function chooseFile(placing=false,filter=null) {
    const formats=app.photo_formats(),accept=filter?{'application/octet-stream':['.'+filter[1]]}:Object.fromEntries(formats.flatMap(f=>f.mime_types.map(m=>[m,f.extensions.map(e=>'.'+e)])));
    if(!placing&&!filter)accept['application/octet-stream']=['.capy'];
    if(window.showOpenFilePicker) return window.showOpenFilePicker({multiple:!filter,...(filter?{id:filter[1],startIn:"downloads"}:{}),types:[{description:filter?.[0]??(placing?delivery.images:delivery.drawing_or_photo),accept}]})
      .then(async handles=>Promise.all(handles.map(async handle=>({file:await handle.getFile(),handle}))));
    return new Promise(resolve=>{
      const input=element("input");input.type="file";input.multiple=!filter;input.accept=Object.values(accept).flat().join(',');input.hidden=true;document.body.append(input);
      const done=value=>{input.remove();resolve(value);};
      input.onchange=()=>done([...input.files].map(file=>({file})));input.oncancel=()=>done(null);input.click();
    });
  }
  async function download(bytes,name,mime) {
    const url=URL.createObjectURL(new Blob([bytes],{type:mime}));
    try {
      return await dialog(()=>delivery.download_file,(form,finish)=>{
        form.append(element("p","",()=>deliveryMessage("download_confirm",{name})));
        const footer=element("footer"),cancelButton=cancel(footer,finish);
        const done=button(()=>delivery.file_saved,()=>finish(true),"suggested-action");done.disabled=true;
        const start=button(()=>delivery.download,()=>{const a=element("a");a.href=url;a.download=name;a.click();done.disabled=false;});
        footer.append(start,done);form.append(footer);return {cancel:cancelButton,primary:done};
      },delivery.download_dialog);
    } finally {URL.revokeObjectURL(url);}
  }
  async function destination(request,format) {
    const old=request.location && handles.get(request.location.uri);
    if(old&&request.type==='save'&&(!old.queryPermission||await old.queryPermission({mode:'readwrite'})==='granted')) {
      let observed=null;
      try{if(old.getFile)observed=await rasterWorker({operation:'fingerprint',file:await old.getFile(),buffers:[]});}catch{}
      if(app.session_destination_matches(observed))return{location:request.location,handle:old,reused:true};
      message(()=>delivery.destination_changed);
    } else if(old&&request.type!=='save') {
      if(!request.repeat)return{location:request.location,handle:old};
      try {
        let permission=await old.queryPermission?.({mode:'readwrite'})??'granted';
        if(permission==='prompt')permission=await old.requestPermission({mode:'readwrite'});
        if(permission==='granted'){await old.getFile();return{location:request.location,handle:old};}
      } catch(error) {if(error?.name==='AbortError')throw error;}

    }
    if(window.showSaveFilePicker) {
      const [extension,mime]=format?exportFormats[format]:["capy","application/vnd.capycanvas"];
      const description=format?formatLabels()[format]:delivery.drawing_type;
      const name=format?request.name.replace(/\.[^.]+$/,"")+"."+extension:request.name;
      const handle=await window.showSaveFilePicker({suggestedName:name,types:[{description,accept:{[mime]:["."+extension]}}]});
      return{location:location(handle.name,handle),handle};
    }
    const extension=format?exportFormats[format][0]:null;
    return {location:location(extension?request.name.replace(/\.[^.]+$/,"")+"."+extension:request.name)};
  }
  const choosePaperImage=()=>new Promise(resolve=>{
    const input=element("input");input.type="file";input.accept="image/*";input.hidden=true;
    const done=file=>{resolve(file);input.remove();};
    input.onchange=()=>done(input.files[0]??null);input.oncancel=()=>done(null);
    document.body.append(input);input.click();
  });
  async function runPaper(id,task=app.paper_task(id)) {
    let result;
    try {
      const file=task.imports()?await choosePaperImage():null;
      if(task.imports()&&!file){if(id!==undefined)dispatch({type:'complete_request',id});return;}
      result=await app.paper_run(task,file);
      const change=app.paper_adopt(task,result,false);if(change)applyChange(change);
    } finally {result?.free();task.free();}
  }
  const newDrawing=createNewDrawing({app,state,applyChange,element,button,icon,dropdown,numberField,importPaper:()=>runPaper(undefined,app.paper_library_import())});
  async function handle(request) {
    if(active.has(request.id))return;active.add(request.id);
    let candidate;
    try {
      if(request.kind.type==='adjacent_drawing'||request.kind.type==='select_drawing'){
        dispatch({type:'complete_request',id:request.id});active.delete(request.id);
        if(request.kind.type==='select_drawing'&&request.kind.close)await close(request.kind.id);
        else await select(request.kind.type==='select_drawing'?request.kind.id:app.adjacent_document(request.kind.forward));
        return;
      }
      if(request.kind.type==='drawings'){dispatch({type:'complete_request',id:request.id});tabs.showSelector();return;}
      if(["soft_proof_setup","sdr_rendition"].includes(request.kind.type)){await proof.run(request.id,request.kind.type==="sdr_rendition");if(app.state().requests.some(r=>r.id===request.id))dispatch({type:"complete_request",id:request.id});return;}
      if(request.kind.type==="paper"){await runPaper(request.id);return;}
      if(request.kind.type!=="document")throw new Error(`Unsupported host request: ${request.kind.type}`);
      const r=request.kind.request,id=request.id;
      if(r.type==="confirm_close") {
        const current=()=>app.state().requests.find(request=>request.id===id)?.kind.request;
        const spec=()=>app.editor_models(innerWidth,innerHeight).document_options;
        const decision=await dialog(()=>current()?.title??r.title,(form,finish)=>{
          form.append(element("p","alert-description",()=>spec().unsaved_description));const footer=element("footer"),cancelButton=cancel(footer,finish),save=button(()=>common.save,()=>finish("save"),"suggested-action");
          footer.append(button(()=>spec().discard_label,()=>finish("discard"),'destructive-action'),save);form.append(footer);return {cancel:cancelButton,primary:save};
        },spec().dialog);
        applyChange(app.respond_document(id,decision??"cancel"));return;
      }
      if(r.type==="properties") {
        const info=await app.document_properties();
        if(!app.state().requests.some(request=>request.id===id))return;
        let view=app.document_properties_copy(info);
        const appearance=await dialog(()=>view.title,(form,finish)=>{
          form.parentNode.id="document-properties-dialog";
          for(const section of ['rows','sources'])if(view[section].length){const group=kit.group(section==='sources'?()=>view.source_images:null);for(const [index]of view[section].entries()){
            const row=kit.row({title:()=>view[section][index][0],description:()=>view[section][index][1]});row.text.classList.add('settings-info');group.list.append(row.line);
          }form.append(group.section);}
          form.localize=()=>{view=app.document_properties_copy(info);};
          const done=button(()=>view.done,()=>finish(false)),proof=button(()=>view.proof,()=>finish(true),'document-proof'),footer=kit.footer({actions:[done,proof]});form.append(footer);return {cancel:done,primary:done,footer};
        },view.dialog);
        applyChange(app.finish_document(id,true));
        if(appearance)proof.run(id);
      } else if(["change_color","color_history","repair_source_profile","rasterize_source"].includes(r.type)) {
        candidate=await chooseDocumentColor({app,dialog,element,button,icon,dropdown,gpuOperation,request:r,id});
        if(candidate?.is_copy?.()) {
          const prepared=await gpuOperation(()=>app.prepare_color_copy(candidate));
          candidate.free();candidate=null;
          applyChange(app.finish_document(id,true));
          let pending=prepared;
          try {await transition(()=>{const next=pending;pending=null;applyChange(app.adopt_document(next,null));});}
          finally {pending?.free();}
        } else if(candidate){const prepared=candidate;candidate=null;applyChange(["repair_source_profile","rasterize_source"].includes(r.type)?app.adopt_source(prepared):app.adopt_color(prepared));wake();}
        else applyChange(app.finish_document(id,false));
      } else if(r.type==="import_lookup") {
        const file=(await chooseFile(false,app.document_file_filter(id)))?.[0]?.file;
        if(!file){applyChange(app.finish_document(id,false));return;}
        const bytes=new Uint8Array(await file.slice(0,app.lookup_text_limit()+1).arrayBuffer());
        candidate=await app.prepare_lookup(id,bytes,file.name);
        const prepared=candidate;candidate=null;applyChange(app.adopt_lookup(prepared));wake();
      } else if(r.type==="copy") {
        await copyClip(id);
      } else if(r.type==="paste") {
        if(nativeKey&&!nativeKey.has(id))nativeDelivery(id);
        const files=nativeDeliveries.has(id)?await nativeDeliveries.get(id):null;
        nativeDeliveries.delete(id);
        if(files){
          if(!app.state().requests.some(request=>request.id===id))return;
          if(!files.length){applyChange(app.finish_document(id,false));return;}
          await images.run(id,()=>files);return;
        }
        const clipboard=await ownedClipboard();
        if(clipboard.own)await images.run(id,()=>clipboard.nonce);
        else await images.run(id,()=>clipboardImage(clipboard.items));
      } else if(r.type==="place") {
        await images.run(id,async()=>(await chooseFile(true))?.map(c=>c.file));
      } else if(["new","open"].includes(r.type)) {
        if(r.type==='new'){
          if(!await newDrawing.run()){if(app.state().requests.some(request=>request.id===id))applyChange(app.finish_document(id,false));return;}
          await openDrawing({request:id});
        }else{
          const chosen=await chooseFile();if(!chosen?.length){applyChange(app.finish_document(id,false));return;}
          await openBatch(chosen,id);
        }
      } else if(r.type==="save"||r.type==="export") {
        if(r.type==="export"&&proof.hasPending()) {
          // Export has only requested its options; no capture or file write has
          // started. Release that request so the pending document edit can
          // commit, then request options against the resulting revision.
          const epoch=app.state().document_file.epoch;
          applyChange(app.finish_document(id,false));
          try {
            await proof.finishPending();
            if(app.state().document_file.epoch===epoch)dispatch({type:"invoke",command:r.repeat?"export_again":"export_document"});
          } catch(error) { message(error); }
          return;
        }
        const choice=r.repeat?null:r.type==="export"?await chooseExport({app,dialog,element,button,icon,dropdown,numberField,gpuOperation,id}):null;
        const recipe=r.repeat?.recipe??null,format=recipe?.format??choice?.format??null;
        if(r.type==="export"&&!format){applyChange(app.finish_document(id,false));return;}
        const target=await destination(r.repeat?{...r,location:r.repeat.location}:r,format);
        if(format){
          const extension=exportFormats[format][0];
          const extensions=extension==='jpg'?['jpg','jpeg']:extension==='tif'?['tif','tiff']:[extension];
          if(!extensions.includes(target.location.name.split('.').at(-1).toLowerCase()))throw deliveryFailure("export_extension",{extension:extensions[0]});
          const master=handles.get(app.state().document_file.location?.uri);
          if(master&&target.handle&&await master.isSameEntry?.(target.handle))throw deliveryFailure("choose_different");
        }
        let output,control,progress,progressLabel,progressPhase="preparing";
        const progressCaption=()=>progressPhase==="cancelling"?delivery.cancelling:exportCopy[progressPhase];
        try {
          if(format){
            control=app.capture_control();progress=createProgressDialog({app,element,button,icon,intent:exportCopy.progress_dialog,title:()=>exportCopy.exporting,body:progressCaption,progressBar:true,
              onCancel:()=>{control.cancel();progressPhase="cancelling";bindCopy(progressLabel,progressCaption);}});progressLabel=progress.label;
          }
          if(recipe)applyChange(app.dispatch({type:"prepare_export",id,owner:r.owner,recipe,location:target.location}));
          else if(format)applyChange(app.prepare_export_dialog(id,r.owner,target.location));
          const bytes=(output=r.type==="save"?await app.save_project(id,target.location):await gpuOperation(()=>app.export_image(id,recipe,control))).blob;
          if(progress){progressPhase="finishing_file";bindCopy(progressLabel,progressCaption);progress.complete();progress.cancel.disabled=true;}

          let success;
          if(target.handle) {
            if(target.reused) {
              const observed=target.handle.getFile?await rasterWorker({operation:'fingerprint',file:await target.handle.getFile(),buffers:[]}):null;
              if(!app.session_destination_matches(observed))throw deliveryFailure('destination_changed');
            }
            await writeDocumentFile(target.handle,bytes,sources.values(),id=>app.finish_session_package(BigInt(id)));success=true;
          } else success=!!await download(bytes,target.location.name,format?exportFormats[format][1]:"application/octet-stream");
          if(success&&format&&!r.repeat)try{await app.remember_export_dialog(id);}catch(error){message(error?.color_feature_error!==undefined?{document_host_error:{type:'export_preferences',reason:error.color_feature_error}}:deliveryFailure('export_preferences',{detail:String(error)}));}
          applyChange(app.finish_document(id,success));
          if(success&&r.type==='save'&&output.fingerprint&&app.state().document_file.location?.uri===target.location.uri)
            app.session_record_destination(target.location,output.fingerprint);
          if(success && r.type==="save" && !app.state().document_file.modified) {
            await recovery.capture();
          }
        } catch(error) {
          const wasCancelled=control?.cancelled();control?.cancel();
          if(wasCancelled)throw new DOMException("Image export cancelled","AbortError");throw error;
        } finally {
          progress?.remove();control?.free();
          if(output)try{await rasterWorker({operation:"output-close",metadata:output.token,buffers:[]});}catch(error){message(deliveryFailure("output_cleanup",{detail:String(error)}));}
        }
      } else throw new Error(`Unknown document operation: ${r.type}`);
    } catch(error) {
      if(request.kind.type==="document" && app.state().requests.some(r=>r.id===request.id)) {
        const cancelled=error?.name==="AbortError";applyChange(app.finish_document(request.id,false,cancelled?undefined:error));
      } else if(app.state().requests.some(r=>r.id===request.id))applyChange(app.finish_host_request(request.id,error));
      else if(error?.name!=="AbortError")message(error);
    } finally {candidate?.free();active.delete(request.id);pruneHandles();}
  }
  async function openClipboard(id,images,control){
    const retire=()=>control.cancel();
    window.addEventListener('pagehide',retire);
    let candidate;
    try {
      candidate=await gpuOperation(()=>app.prepare_clipboard_document(id,images,()=>control.cancelled()));
      if(control.cancelled())throw new DOMException("Paste cancelled","AbortError");
      applyChange(app.finish_document(id,true));
      await transition(()=>{
        if(control.cancelled())throw new DOMException("Paste cancelled","AbortError");
        const prepared=candidate;candidate=null;applyChange(app.adopt_document(prepared,null));
      });
    } finally {window.removeEventListener('pagehide',retire);candidate?.free();}
  }
  async function readyToPark(){
    const deadline=performance.now()+30000;
    while(!app.document_park_ready()){
      if(performance.now()>deadline)throw transportFailure("switch_operation");
      wake();await new Promise(resolve=>setTimeout(resolve,8));
    }
  }
  const trim=()=>app.await_document_trim().catch(error=>{const detail=String(error);message(()=>app.document_storage_retained(detail));});
  async function transition(action,cancel){
    if(changing)throw transportFailure("change_in_progress");
    changing=true;tabs.cancel();
    let activity;
    const blocker=element('div','document-transition');blocker.setAttribute('role','status');blocker.append(element('span','',()=>delivery.switching_drawing));document.body.append(blocker);
    const controls=[...canvas.parentElement.parentElement.children].filter(node=>node!==canvas.parentElement&&!node.inert);
    for(const node of controls)node.inert=true;
    try{
      activity=app.prepare_document_switch();await proof.pause();await readyToPark();
      await action();
      await resumeCanvas();
      trim().catch(message);
      recovery.autosave().catch(message);
    }catch(error){cancel?.();throw error;}finally{activity?.free();changing=false;blocker.remove();for(const node of controls)node.inert=false;proof.resume();tabs.refresh(true);pruneHandles();wake();}
  }
  async function select(id){
    if(id==null||String(id)===String(app.document_tabs(0).selected))return;
    if(active.size||batching||closing||hasModalDialog())throw transportFailure("switch_dialog");
    await transition(()=>applyChange(app.select_document(BigInt(id))));
  }
  async function close(id){
    await select(id);
    if(changing||batching||active.size)throw transportFailure("close_operation");
    const deadline=performance.now()+30000;
    while(!app.document_close_available()){
      if(performance.now()>deadline)throw transportFailure("close_operation");
      wake();await new Promise(resolve=>setTimeout(resolve,8));
    }
    if(String(id)!==String(app.document_tabs(0).selected))throw transportFailure("selected_changed");
    dispatch({type:'invoke',command:'close_document'});
  }
  async function openDrawing({request=null,file=null,bytes}){
    if(request===null){
      const change=app.dispatch({type:'invoke',command:'open_document'});
      const pending=app.state().requests.find(r=>r.kind.type==='document'&&r.kind.request.type==='open');
      if(!pending)throw transportFailure("open_operation");
      request=pending.id;active.add(request);
      applyChange(change);
    }
    const id=request??0,fileState=app.state().document_file,target=file?location(file.file.name,file.handle):null;
    let cancelled=false,candidate;
    const progress=createProgressDialog({app,element,button,icon,intent:bootstrap.progress_dialog,title:()=>bootstrap.opening_files,body:()=>bootstrap.preparing_document,
      onCancel:()=>{cancelled=true;rasterWorker({operation:'cancel-read',metadata:'',buffers:[]}).catch(()=>{});}});
    try{
      const original=file?.file??(bytes instanceof Blob?bytes:new Blob([bytes]));
      app.admit_document_input(BigInt(original.size),new Uint8Array(await original.slice(0,4).arrayBuffer()));
      candidate=await gpuOperation(()=>app.prepare_document(id,bytes==null&&!file?undefined:original,fileState.epoch,fileState.revision,target?.name,interpretation=>chooseSourceProfile({app,dialog,element,button,icon,dropdown,interpretation}),()=>cancelled));
      if(cancelled)throw new DOMException('Opening cancelled','AbortError');
      if(app.package_view(candidate)){
        progress.remove();
        await showPackage(candidate,original,target?.name??"drawing.capy",file?.handle);
        if(request!==null)applyChange(app.finish_document(request,false));
        return false;
      }
      if(request!==null)applyChange(app.finish_document(request,true));
      await transition(()=>{const prepared=candidate;candidate=null;applyChange(app.adopt_document(prepared,target));});
      const selected=String(app.document_tabs(0).selected);
      sources.delete(selected);if(file?.handle)sources.set(selected,{id:selected,handle:file.handle});
      if(target&&app.state().document_file.location?.uri===target.uri) {
        const fingerprint=await rasterWorker({operation:'fingerprint',file:original,buffers:[]});
        if(app.state().document_file.location?.uri===target.uri)app.session_record_destination(target,fingerprint);
      }
      return true;
    }catch(error){
      if(request!==null&&app.state().requests.some(r=>r.id===request))applyChange(app.finish_document(request,false,file||error?.name==='AbortError'?undefined:error));
      throw error;
    }finally{candidate?.free();progress.remove();if(request!==null)active.delete(request);}
  }
  async function showPackage(candidate,original,name,originalHandle) {
    const model=app.package_view(candidate),preview=app.package_preview(candidate);
      await dialog(()=>model.status,(form,finish)=>{
        if(model.body)form.append(element("p","alert-description",model.body));
        for(const output of model.outputs)form.append(element("p","",output.name));
        if(preview){const image=element("canvas");[image.width,image.height]=model.extent;image.setAttribute("aria-label",model.status);image.style.maxWidth="100%";image.style.maxHeight="60vh";
          image.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(preview.pixels.buffer,preview.pixels.byteOffset,preview.pixels.byteLength),...model.extent),0,0);form.append(image);}
        const footer=element("footer");
        const savePart=async(bytes,filename,mime,previewOnly)=>{
          try {
            if(window.showSaveFilePicker){
              const handle=await window.showSaveFilePicker({suggestedName:filename});
              if(previewOnly&&originalHandle&&await originalHandle.isSameEntry(handle))throw new Error(model.destination_error);
              const stream=await handle.createWritable();
              try{await stream.write(bytes);await stream.close();}catch(error){await stream.abort();throw error;}
            }else await download(bytes,filename,mime);
          }catch(error){if(error?.name!=="AbortError")message(String(error));}
        };
        if(model.capabilities.copy_original)footer.append(button(()=>model.copy_original,()=>savePart(original,name,"application/vnd.capycanvas",false)));
        if(model.capabilities.export&&preview)footer.append(button(()=>model.export_preview,()=>savePart(new Blob([preview.encoded],{type:"image/png"}),name.replace(/\.[^.]+$/,"")+".png","image/png",true)));
        const close=button(()=>model.close,()=>finish(null));footer.append(close);form.append(footer);return {cancel:close,primary:close};
      },model.dialog);
  }
  async function openError(name){
    await dialog(()=>bootstrap.cannot_open_file,(form,finish)=>{
      form.parentNode.id='file-launch-error';form.append(element('p','alert-description',()=>app.file_open_failure(name)));
      const ok=button(()=>bootstrap.ok,()=>finish(null)),footer=element('footer');footer.append(ok);form.append(footer);return {cancel:ok,primary:ok};
    },bootstrap.file_error_dialog);
  }
  async function openBatch(files,request=null){
    if(batching)throw transportFailure("batch_opening");
    batching=true;
    try{for(const [index,file] of files.entries()){
      try{await openDrawing({request:index===0?request:null,file});}
      catch(error){if(error?.name==='AbortError')break;console.debug(error);await openError(file.file.name);}
    }}finally{batching=false;tabs.refresh(true);}
  }
  async function openFiles(files){
    if(active.size||batching||changing||closing||hasModalDialog())throw transportFailure("open_drawings_operation");
    await openBatch(files.map(value=>value.file?value:{file:value}));
  }
  const handleStore=createFileHandleStore();
  async function restoreSession(key,recovered,initial,activate,identity) {
    const observe=async location=>{
      const handle=location?.uri?await handleStore.read(location.uri):null;
      if(!handle)return null;
      try {
        if(await handle.queryPermission({mode:'read'})!=='granted')return null;
        return await rasterWorker({operation:'fingerprint',file:await handle.getFile(),buffers:[]});
      } catch {return null;}
    };
    let candidate=await app.prepare_session_restart(key,recovered,observe);
    if(!candidate)return null;
    try {
      while(closing||changing)await new Promise(resolve=>setTimeout(resolve,50));
      const replace=activate&&app.session_can_replace_startup(initial);
      let adopted;
      const publish=()=>{const prepared=candidate;candidate=null;adopted=app.adopt_session_restart(prepared,initial,BigInt(identity),activate);applyChange(adopted.change);};
      if(replace)await transition(publish);else publish();
      const state=app.session_stamp_for(BigInt(adopted.id)).state;
      for(const uri of new Set([state.location?.uri,state.last_export?.location.uri])) {
        if(uri){const handle=await handleStore.read(uri);if(handle)handles.set(uri,handle);}
      }
      return adopted.id;
    } finally {candidate?.free();}
  }
  const recovery=createDocumentRecovery({app,message,restore:restoreSession,remember:rows=>handleStore.remember(rows),settled:trim,
    reserve:ids=>app.reserve_session_ids(ids.map(BigInt)),failed:detail=>dialog(()=>bootstrap.recovery.title,(form,finish)=>{
      form.append(element('p','',()=>bootstrap.recovery.explanation));if(detail)form.append(element('p','diagnostic-detail',detail));
      const footer=element('footer'),later=button(()=>bootstrap.recovery.later,()=>finish('later')),retry=button(()=>bootstrap.recovery.retry,()=>finish('retry'),'suggested-action');
      footer.append(later,button(()=>bootstrap.recovery.discard,()=>finish('discard')),retry);form.append(footer);return {cancel:later,primary:retry};
    },bootstrap.recovery.dialog),
    handles:id=>{const state=app.session_stamp_for(BigInt(id)).state;return [...new Set([state.location?.uri,state.last_export?.location.uri])].flatMap(uri=>{const handle=handles.get(uri);return typeof FileSystemFileHandle!=='undefined'&&handle instanceof FileSystemFileHandle?[{uri,handle}]:[];});},order:order=>applyChange(app.restore_session_order(order)),
    canOffer:()=>canvasReady()&&!document.hidden&&!active.size&&!batching&&!changing&&!closing&&!hasModalDialog()&&app.document_park_ready()});
  const tabs=createDrawingTabs({app,element,button,icon,applyChange,select,close,openFiles,message,busy:()=>changing||batching||closing,showMenu});
  return {title:tabs.root,key(event,send){
    if(!event.altKey&&((event.ctrlKey||event.metaKey)&&app.shortcut_key_is(event.key,latinKey(event),'v')
      ||event.shiftKey&&!event.ctrlKey&&!event.metaKey&&event.key==='Insert')){
      keyboardPaste=true;setTimeout(()=>{keyboardPaste=false;},0);
      if(!navigator.clipboard?.read){
        nativeKey=!event.repeat&&!event.defaultPrevented&&!editing(event.target)?new Set(app.state().requests.map(request=>request.id)):null;
        try {send();} finally {nativeKey=null;}
        return true;
      }
    }
    return tabs.key(event);
  },allowNativePaste,select,close,openFiles,busy:()=>changing||batching||closing||active.size>0,
    interactionBusy:()=>changing||batching||closing||active.size>0&&app.state().requests.some(request=>active.has(request.id)),showSelector:tabs.showSelector,
    mountProof:proof.mount,localize(){localizeProfileLibraries();for(const form of openDialogs)form.localize?.();newDrawing.localize();proof.sync();tabs.refresh(true);},handle,autosave:recovery.autosave,startRecovery:recovery.start,loadPapers:async()=>{await runPaper(undefined);await runPaper(undefined,app.tip_library_list());},refresh(){
    proof.sync();tabs.refresh();newDrawing.refresh();
    const requests=new Set(app.state().requests.map(request=>request.id));
    if(nativePending&&!requests.has(nativePending.id))finishNativePaste();
    for(const id of nativeDeliveries.keys())if(!requests.has(id))nativeDeliveries.delete(id);
    const published=state();
    if(closing||changing||!published.document_file.close_ready)return;
    closing=true;
    const id=app.document_tabs(0).selected;
    transition(async()=>{let prepared=app.prepare_document_close(screenInfo());try{await recovery.retire(id,true);const close=prepared;prepared=null;applyChange(app.commit_document_close(close));}finally{prepared?.free();}},()=>applyChange(app.cancel_document_close()))
      .catch(message)
      .finally(()=>{closing=false;tabs.refresh(true);pruneHandles();});
  }};
}
