import assert from 'node:assert/strict';
import {test} from 'node:test';
import {FakeElement} from './fake-dom.mjs';
import {actionField,choiceField,createToolbarComponent} from './toolbar-components.js';
import {refreshCopy} from './localization.js';

class Element extends FakeElement {
  constructor(tag,doc){super();Object.assign(this,{tagName:tag,ownerDocument:doc,children:[],attributes:new Map(),listeners:{},dataset:{},style:{setProperty(){}},value:'',isConnected:true});this.classList={add:(...values)=>this.classes(...values),remove:(...values)=>this.classes(...values.map(value=>'!'+value)),contains:value=>(this.className??'').split(' ').includes(value),toggle:(value,on)=>this.classes((on??!this.classList.contains(value))?value:'!'+value)};}
  classes(...values){const classes=new Set((this.className??'').split(' ').filter(Boolean));for(const value of values)value.startsWith('!')?classes.delete(value.slice(1)):classes.add(value);this.className=[...classes].join(' ');}
  get firstChild(){return this.children[0];}
  get ariaLabel(){return this.getAttribute('aria-label');}
  set ariaLabel(value){this.setAttribute('aria-label',value);}
  get textContent(){return this.children.map(node=>node.nodeType===3?node.nodeValue:node.textContent).join('');}
  set textContent(value){this.replaceChildren(this.ownerDocument.createTextNode(value));}
  insertBefore(node,before){node.parentNode=this;this.children.splice(before?this.children.indexOf(before):this.children.length,0,node);return node;}
  replaceChildren(...nodes){this.children.forEach(node=>node.parentNode=null);this.children=[];this.append(...nodes);}
  remove(){if(this.parentNode)this.parentNode.children.splice(this.parentNode.children.indexOf(this),1);this.parentNode=null;this.isConnected=false;}
  removeAttribute(name){this.attributes.delete(name);}
  toggleAttribute(name,on){on?this.setAttribute(name,''):this.removeAttribute(name);}
  dispatch(type,extra={}){for(const handler of this.listeners[type]??[])handler({target:this,preventDefault(){},stopPropagation(){},...extra});}
  click(){this.dispatch('click');}
  focus(){this.ownerDocument.activeElement=this;this.dispatch('focus');}
  select(){this.setSelectionRange(0,this.value.length);}
  setSelectionRange(start,end){this.selectionStart=start;this.selectionEnd=end;}
  contains(node){return this===node||this.children.some(child=>child.contains?.(node));}
  matches(selector){return selector===':popover-open'?!!this.open:selector.startsWith('.')?this.classList.contains(selector.slice(1)):this.tagName===selector;}
  querySelectorAll(selector){return this.children.flatMap(node=>node.tagName?[...(node.matches(selector)?[node]:[]),...node.querySelectorAll(selector)]:[]);}
  querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
  setPointerCapture(){}
  getBoundingClientRect(){return {x:10,y:10,right:110,bottom:110,width:100,height:100};}
  showPopover(){this.open=true;}
  getContext(){return {createLinearGradient:(...bounds)=>{const gradient={bounds,stops:[]};(this.gradients??=[]).push(gradient);return {addColorStop:(offset,color)=>gradient.stops.push([offset,color])};},resetTransform(){},clearRect:()=>{this.drawnImage=undefined;},scale(){},save(){},beginPath(){},rect(){},clip(){},drawImage:image=>{this.drawnImage=image;this.drawCount=(this.drawCount??0)+1;},fillRect(){},restore(){},measureText:text=>({width:text.length*6})};}
}
function harness(t,standalone=false,fixed=false,initiallyDisabled=false){
  const globals=['document','window','getComputedStyle','innerWidth','innerHeight','devicePixelRatio','requestAnimationFrame','cancelAnimationFrame'],original=Object.fromEntries(globals.map(key=>[key,globalThis[key]])),doc={createTextNode:nodeValue=>({nodeType:3,nodeValue:String(nodeValue)}),addEventListener(){},removeEventListener(){}};
  const frames=new Map();let frameId=0;
  doc.createElement=tag=>new Element(tag,doc);Object.assign(globalThis,{document:doc,window:{addEventListener(){},removeEventListener(){}},innerWidth:1000,innerHeight:800,devicePixelRatio:1,requestAnimationFrame:callback=>{frames.set(++frameId,callback);return frameId;},cancelAnimationFrame:id=>frames.delete(id),getComputedStyle:()=>({color:'#fff',backgroundColor:'#333',fontWeight:'400',fontSize:'12px',fontFamily:'sans'})});
  let root;t.after(()=>{root?.disposeComponent();for(const[key,value]of Object.entries(original))if(value===undefined)delete globalThis[key];else globalThis[key]=value;});
  let language='en',stamps=0,layouts=0,expressions=0,actionHandler;const actions=[],stampQueries=[],previewRequests=[],workerRequests=[],numeric={kind:'slider',min:0,max:100,soft_min:0,soft_max:100,scale:1,step:1,digits:0};
  let stampReply=(_,known)=>({request_id:1n,pending:false,width:1,height:1,alpha:new Uint8Array(known===1n?[]:[255]),extent:1,view_scale:1});
  let workerReply=async request=>({alpha:request.buffers[0],closed:0,close(){this.closed++;}});
  const rasterWorker=request=>{assert.equal(request.operation,'alpha-image');assert.deepEqual(request.metadata,{width:1,height:1});assert.equal(request.buffers.length,1);assert.ok(request.buffers[0] instanceof Uint8Array);workerRequests.push(request);return workerReply(request);};
  const formatted=value=>({value,text:String(value),edit:String(value),fill:value/100});
  const app={phone_slider_stretch_distance:()=>null,native_caption:request=>{assert.equal(request.type,'numeric_error');assert.equal(request.reason.reason,'invalid_expression');return`${language}:invalid`;},catalog:()=>({panel_metrics:{control_height:26},native_copy:{tool_controls:Object.fromEntries(['more_options','remove_bookmark','bookmark_value'].map(key=>[key,`${language}:${key}`]))}}),numeric_labels:label=>({edit:`${language}:edit:${label}`,decrease:'-',increase:'+'}),number_input:request=>formatted(request.value),toolbar_stamp:(context,known)=>{stampQueries.push({context,known});const next=stampReply(context,known);if(next?.alpha.length)stamps++;return next;},toolbar_ui:request=>{
    if(request.type==='slider_readout')return {value:'5',unit:'px',metrics:{inset:4,gap:2,units_below:false}};
    if(request.type==='slider_spec')return numeric;
    if(request.type==='slider_scale')return request.cross/36;
    if(request.type==='slider_layout')return {cap:{x:0,y:0,width:0,height:0},track:{x:0,y:0,width:request.width,height:request.height},show_value:false,stretch_distance:144};
    if(request.type==='slider_stretch')return .5;
    if(request.type==='slider_bookmark_value')return 5;
    if(request.type==='slider_dragging')return true;
    if(request.type==='slider_paint')return {inset:2,cross:18,wide:8,narrow:2.5,tip:[3,1],mark:[14,2],thumb:[12,28],radius:4};
    if(request.type==='slider_placement')return ['bottom',{x:10,y:118,width:request.side,height:request.side}];
    if(request.type==='choice_style'){assert.equal(request.labeled,true);return{size:[36,36],icon:16};}if(request.type==='options_layout'){layouts++;return{more:{},fields:language==='en'?request.sizes.map(()=>({width:100,height:30})):request.sizes.map(()=>null)};}if(request.type==='style')return{size:[100,30],labeled:true,gap:4};if(request.type==='numeric_info')return{samples:['0','100'],icon:'size'};if(request.type==='number'){if(request.request.operation.type==='expression'){expressions++;throw{numeric_error:{reason:'invalid_expression'},message:`${language}:invalid`};};return formatted(request.request.value);}if(request.type==='slider_preview'){previewRequests.push(request);return{side:100,radius:4,caption:{},bookmark:{},icon:16,text:'5 px',viewport:{x:0,y:0,width:100,height:100},opacity:1,stamp:{x:0,y:0,width:100,height:100}};}
    throw Error(request.type);
  }};
  const element=(tag,cls,text)=>{const node=doc.createElement(tag);node.className=cls??'';if(text!=null)node.textContent=text;return node;},button=(text,action,cls)=>{const node=element('button',cls,text);node.addEventListener('click',action);return node;},icon=name=>element('svg',name);
  const tile=()=>({id:'test',slider_style:{show_value:false,expand:false},label:`${language}:slider`,control:{kind:standalone?'brush_size_slider':'tool_options'},component:{context:{type:'brush'},numeric:standalone&&!initiallyDisabled?{id:'size',label:`${language}:size`,group:`${language}:group`,numeric,value:5}:null,bookmarks:initiallyDisabled?[]:[{value:5,fill:.05,selected:true}],options:standalone?[]:[{Numeric:{id:'size',label:`${language}:size`,group:`${language}:group`,numeric,value:5}},{Choice:{id:'mode',label:`${language}:mode`,items:[{label:`${language}:first`,icon:'a',selected:true,action:{type:'set_name',name:'literal label',label:'literal English user content'}},{label:`${language}:second`,icon:'b',selected:false,action:{type:'set_name',name:'literal second'}}]}},{Action:{checkable:false,state:{id:'run',icon:'run',label:`${language}:run`,tooltip:`${language}:help`,enabled:true,selected:false}}}]}});
  root=createToolbarComponent({app,...(fixed?{control:tile().control,presentation:tile()}:{tile:tile()}),view:{tile_style:'small'},element,button,icon,dispatch:action=>{actions.push(action);actionHandler?.(action);},draggable(){assert.equal(fixed,false);},target(){assert.equal(fixed,false);},place(){},panel:'tools',rasterWorker});
  return {app,root,tile,doc,actions,stampQueries,previewRequests,workerRequests,onAction:fn=>{actionHandler=fn;},expressions:()=>expressions,layouts:()=>layouts,stamps:()=>stamps,stampReply(fn){stampReply=fn;},workerReply(fn){workerReply=fn;},async flush(){for(let i=0;i<4;i++)await Promise.resolve();},pendingFrames:()=>frames.size,frame(){const callbacks=[...frames.values()];frames.clear();callbacks.forEach(callback=>callback());},switch(tag){language=tag;refreshCopy(app);root.updateComponent(tile());}};
}

test('toolbar caption publication retains dirty numeric editors, option popup rows and literal action payloads',t=>{
  const h=harness(t);h.root.layoutComponent({width:800,height:30},'horizontal');const number=h.root.querySelector('.number-control'),entry=number.entry,choice=h.root.querySelector('.toolbar-choice');number.valueButton.click();entry.value='1é雪{draft}';entry.dispatch('input');entry.setSelectionRange(1,5);entry.focus();assert.equal(number.commit(),false);const expressions=h.expressions();choice.querySelector('button').click();
  const popup=h.root.querySelector('.toolbar-editor-popover'),rows=popup.querySelectorAll('button'),controls=h.root.querySelectorAll('input'),caption=choice.querySelector('.toolbar-choice-label');
  const layouts=h.layouts();h.switch('fr');assert.equal(h.expressions(),expressions,'publication never reparses retained numeric error');assert.equal(entry.title,'fr:invalid');assert.equal(h.layouts(),layouts,'caption publication does not refit away the focused draft');assert.ok(h.root.querySelector('.number-control')===number,'numeric native control retained');assert.ok(h.root.querySelector('.toolbar-editor-popover')===popup,'native options popup retained');assert.deepEqual(popup.querySelectorAll('button'),rows);assert.deepEqual(h.root.querySelectorAll('input'),controls);assert.equal(entry.value,'1é雪{draft}');assert.deepEqual([entry.selectionStart,entry.selectionEnd],[1,5]);assert.equal(h.doc.activeElement,entry);assert.equal(entry.getAttribute('aria-label'),'fr:size');assert.equal(number.valueButton.getAttribute('aria-label'),'fr:edit:fr:size');assert.ok(choice.querySelector('.toolbar-choice-label')===caption);assert.equal(caption.textContent,'fr:first');assert.equal(rows[1].textContent,'fr:second');assert.equal(choice.getAttribute('aria-label'),'fr:mode');assert.equal(h.root.querySelector('.toolbar-action').querySelector('button').getAttribute('aria-label'),'fr:run');assert.deepEqual(h.actions,[]);
  rows[1].click();assert.deepEqual(h.actions,[{type:'toolbar_edit',context:{type:'brush'},action:{type:'set_name',name:'literal second'}}]);
  const changed=h.tile();changed.component.options[1].Choice.items[0].action.label='literal changed English user content';h.root.updateComponent(changed);assert.ok(h.root.querySelector('.number-control')!==number,'literal action payload changes still rebuild');
  const old=h.root.querySelector('.number-control');h.root.updateComponent({...h.tile(),component:{...h.tile().component,context:{type:'different'}}});assert.ok(h.root.querySelector('.number-control')!==old,'semantic context change still rebuilds');
});

test('an open toolbar number popup retains its draft, selection and native editor across captions',t=>{
  const h=harness(t);h.root.layoutComponent({width:100,height:300},'vertical');h.root.querySelector('.toolbar-number-face').click();const popup=h.root.querySelector('.toolbar-editor-popover'),number=popup.querySelector('.number-control'),entry=number.entry;
  number.valueButton.click();entry.value='12é雪 invalid';entry.dispatch('input');entry.focus();entry.setSelectionRange(2,6);h.switch('de');assert.ok(h.root.querySelector('.toolbar-editor-popover')===popup);assert.ok(popup.querySelector('.number-control')===number);assert.equal(entry.value,'12é雪 invalid');assert.deepEqual([entry.selectionStart,entry.selectionEnd],[2,6]);assert.equal(h.doc.activeElement,entry);assert.equal(entry.getAttribute('aria-label'),'de:size');assert.equal(number.valueButton.getAttribute('aria-label'),'de:edit:de:size');assert.deepEqual(h.actions,[]);
});

test('toolbar bookmark preview keeps its native popup and stamp while captions follow current shared copy',async t=>{
  const h=harness(t,true),cap=h.root.querySelector('.toolbar-slider-cap');cap.click();await h.flush();const popup=h.root.querySelector('.toolbar-brush-preview'),bookmark=popup.querySelector('.toolbar-preview-bookmark'),slider=h.root.querySelector('.number-slider');
  assert.equal(bookmark.title,'en:remove_bookmark');h.switch('ru');assert.equal(h.root.querySelector('.toolbar-brush-preview'),popup);assert.equal(popup.querySelector('.toolbar-preview-bookmark'),bookmark);assert.equal(h.root.querySelector('.number-slider'),slider);assert.equal(h.stamps(),1);assert.equal(bookmark.title,'ru:remove_bookmark');assert.equal(bookmark.getAttribute('aria-label'),'ru:remove_bookmark');assert.equal(h.root.querySelector('.toolbar-more').title,'ru:more_options');assert.equal(cap.title,'ru:size');assert.equal(slider.getAttribute('aria-label'),'ru:size');assert.deepEqual(h.actions,[]);
  const next=h.tile();next.component.bookmarks[0].selected=false;h.root.updateComponent(next);assert.equal(bookmark.title,'ru:bookmark_value');bookmark.click();assert.equal(h.actions[0].action.type,'toggle_slider_bookmark');
});

test('toolbar preview polls ready and pending stamps, retains bitmaps and forwards BigInt identities',async t=>{
  const h=harness(t,true);let reply=null;h.stampReply(()=>reply);
  h.root.querySelector('.toolbar-slider-cap').click();
  const popup=h.root.querySelector('.toolbar-brush-preview'),canvas=popup.querySelector('canvas');
  assert.equal(canvas.drawnImage,undefined);assert.equal(h.pendingFrames(),1);assert.equal(h.stamps(),0);
  reply={request_id:1n,pending:false,width:1,height:1,alpha:new Uint8Array([191]),extent:1,view_scale:1};h.frame();await h.flush();
  const first=canvas.drawnImage;
  assert.equal(first.alpha,reply.alpha);assert.equal(canvas.dataset.previewRequest,'1');assert.equal(h.pendingFrames(),1,'ready previews keep polling');
  reply={...reply,pending:true,alpha:new Uint8Array()};h.root.updateComponent(h.tile());
  assert.equal(canvas.drawnImage,first,'old image remains visible during the next GPU request');assert.equal(h.pendingFrames(),1);
  h.frame();assert.equal(canvas.drawnImage,first);assert.equal(h.pendingFrames(),1);assert.equal(h.stamps(),1);
  let prepared;h.workerReply(request=>new Promise(resolve=>{prepared=()=>resolve({alpha:request.buffers[0],closed:0,close(){this.closed++;}});}));
  reply={request_id:2n,pending:false,width:1,height:1,alpha:new Uint8Array([63]),extent:2,view_scale:1};h.frame();
  assert.equal(canvas.drawnImage,first,'old bitmap remains visible while the worker prepares its replacement');assert.equal(first.closed,0);
  prepared();await h.flush();
  const second=canvas.drawnImage;
  assert.notEqual(second,first);assert.equal(first.closed,1);assert.equal(second.alpha,reply.alpha);assert.equal(canvas.dataset.previewRequest,'2');assert.equal(h.pendingFrames(),1);
  reply={...reply,alpha:new Uint8Array()};h.root.updateComponent(h.tile());
  assert.equal(canvas.drawnImage,second,'metadata does not rebuild an image');assert.equal(h.stamps(),2);assert.equal(h.workerRequests.length,2);
  assert.deepEqual(h.stampQueries.map(query=>query.known),[undefined,undefined,1n,1n,1n,2n]);
  assert.ok(h.stampQueries.every(query=>query.context.type==='brush'));assert.deepEqual(h.actions,[],'GPU polling never edits document history');
  const draws=canvas.drawCount;
  for(let i=0;i<2;i++){h.frame();assert.equal(h.pendingFrames(),1);assert.equal(canvas.drawCount,draws,'idle metadata does not repaint the settled popup');}
  assert.equal(canvas.drawnImage,second);assert.equal(h.workerRequests.length,2,'idle metadata does not request another bitmap');
  reply={...reply,view_scale:2};h.frame();
  assert.equal(canvas.drawCount,draws+1,'a new view scale repaints the settled popup');assert.equal(h.previewRequests.at(-1).view_scale,2);assert.equal(canvas.drawnImage,second);
  reply={request_id:3n,pending:false,width:1,height:1,alpha:new Uint8Array([31]),extent:2,view_scale:2};h.frame();prepared();await h.flush();
  const third=canvas.drawnImage;
  assert.notEqual(third,second);assert.equal(canvas.dataset.previewRequest,'3','brush changes arrive without a tile-view update');assert.equal(canvas.drawCount,draws+2);
  assert.equal(second.closed,1);assert.equal(h.workerRequests.length,3);assert.equal(h.stampQueries.at(-1).known,2n);
  const queried=h.stampQueries.length;h.root.disposeComponent();h.frame();
  assert.equal(h.stampQueries.length,queried,'closed popup does not poll');assert.equal(h.pendingFrames(),0);assert.equal(third.closed,1);assert.deepEqual(h.actions,[]);
});

test('toolbar preview coalesces bitmap work and closes stale results across reopen and disposal',async t=>{
  const h=harness(t,true),jobs=[],cap=h.root.querySelector('.toolbar-slider-cap');
  h.workerReply(()=>new Promise(resolve=>jobs.push(resolve)));
  h.stampReply(()=>({request_id:BigInt(h.stampQueries.length),pending:false,width:1,height:1,alpha:new Uint8Array([127]),extent:1,view_scale:1}));
  cap.click();const old=h.root.querySelector('.toolbar-brush-preview');
  h.root.updateComponent(h.tile());h.root.updateComponent(h.tile());
  assert.equal(jobs.length,1);assert.equal(h.stampQueries.length,1,'one bitmap preparation in flight');
  old.remove();cap.click();const opened=h.root.querySelector('.toolbar-brush-preview');assert.notEqual(opened,old);
  const stale={closed:0,close(){this.closed++;}};jobs[0](stale);await h.flush();
  assert.equal(stale.closed,1);assert.equal(opened.querySelector('canvas').drawnImage,undefined);assert.equal(h.pendingFrames(),1,'reopen resumes after the old promise');
  h.frame();assert.equal(jobs.length,2);assert.equal(h.stampQueries[1].known,undefined);
  const image={closed:0,close(){this.closed++;}};jobs[1](image);await h.flush();
  assert.equal(opened.querySelector('canvas').drawnImage,image);assert.equal(image.closed,0);
  opened.remove();cap.click();assert.equal(image.closed,1,'reopening retires the displayed bitmap');assert.equal(jobs.length,3);
  h.root.disposeComponent();const retired={closed:0,close(){this.closed++;}};jobs[2](retired);await h.flush();
  assert.equal(retired.closed,1,'result arriving after disposal is closed');assert.equal(h.pendingFrames(),0);assert.deepEqual(h.actions,[]);
});


test('labeled segmented choices retain radio controls and publish captions and actions',t=>{
  const h=harness(t),element=(tag,cls,text)=>{const n=h.doc.createElement(tag);n.className=cls??'';if(text!=null)n.textContent=text;return n;},button=(text,action)=>{const n=element('button','',text);n.addEventListener('click',action);return n;};
  const spec=language=>({id:'zoom-drag',label:`${language}:Drag`,labeled:true,segmented:true,items:['Left/right','Up/down','Area','Click only'].map((name,i)=>({label:`${language}:${name}`,icon:['zoom-scrub-horizontal','zoom-scrub-vertical','zoom-area','zoom-no-drag'][i],selected:i===0,action:{type:'zoom_tool',action:i<2?{kind:'smooth',direction:i?'vertical':'horizontal'}:{kind:'drag',value:i===2?'area':'click_only'}}}))});
  const field=choiceField({app:h.app,element,button,icon:name=>element('svg',name)},spec('en'),action=>h.actions.push(action)),group=field.row.querySelector('.toolbar-segments'),label=field.row.querySelector('.toolbar-option-label'),radios=group.querySelectorAll('button'),icons=radios.map(n=>n.querySelector('svg'));
  assert.equal(label.textContent,'en:Drag');assert.equal(group.getAttribute('role'),'radiogroup');assert.deepEqual(radios.map(n=>n.textContent),['','','','']);assert.deepEqual(radios.map(n=>n.querySelector('svg').className),['zoom-scrub-horizontal','zoom-scrub-vertical','zoom-area','zoom-no-drag']);assert.deepEqual(radios.map(n=>n.title),['en:Left/right','en:Up/down','en:Area','en:Click only']);radios[1].focus();
  const translated=spec('fr');translated.items[0].selected=false;translated.items[1].selected=true;field.update({Choice:translated});
  assert.equal(field.row.querySelector('.toolbar-option-label'),label);assert.deepEqual(group.querySelectorAll('button'),radios);assert.deepEqual(radios.map(n=>n.querySelector('svg')),icons);assert.equal(h.doc.activeElement,radios[1]);assert.equal(group.getAttribute('aria-label'),'fr:Drag');assert.equal(label.textContent,'fr:Drag');assert.deepEqual(radios.map(n=>n.getAttribute('aria-checked')),['false','true','false','false']);assert.deepEqual(radios.map(n=>n.textContent),['','','','']);assert.deepEqual(radios.map(n=>n.title),['fr:Left/right','fr:Up/down','fr:Area','fr:Click only']);assert.deepEqual(radios.map(n=>n.getAttribute('aria-label')),['fr:Left/right','fr:Up/down','fr:Area','fr:Click only']);assert.deepEqual(h.actions,[]);
  radios[1].click();assert.deepEqual(h.actions,[{type:'zoom_tool',action:{kind:'smooth',direction:'vertical'}}]);
});


test('iconless checkable actions retain a native checkbox and publish copy and selection',t=>{
  const h=harness(t),element=(tag,cls,text)=>{const n=h.doc.createElement(tag);n.className=cls??'';if(text!=null)n.textContent=text;return n;},button=(text,action)=>{const n=element('button','',text);n.addEventListener('click',action);return n;};
  const spec=(language,selected)=>({checkable:true,state:{id:'center_zoom_clicks',icon:null,label:`${language}:Center on click`,tooltip:`${language}:Center help`,enabled:true,selected}});
  const field=actionField({element,button,icon:()=>{throw Error('iconless checkbox must not request an icon');}},spec('en',false),action=>h.actions.push(action)),input=field.row.querySelector('input'),label=field.row.tagName==='label'?field.row:field.row.querySelector('label');
  assert.ok(input,'native checkbox exists');assert.equal(input.type,'checkbox');assert.ok(label.contains(input));assert.equal(input.checked,false);input.focus();
  field.update({Action:spec('fr',true)});assert.equal(field.row.querySelector('input'),input);assert.equal(field.row.tagName==='label'?field.row:field.row.querySelector('label'),label);assert.equal(h.doc.activeElement,input);assert.equal(input.checked,true);assert.equal(input.getAttribute('aria-label'),'fr:Center on click');assert.ok(label.textContent.includes('fr:Center on click'));assert.deepEqual(h.actions,[]);
  input.checked=false;input.dispatch('change');assert.deepEqual(h.actions,[{type:'invoke',command:'center_zoom_clicks'}]);
});


test('fractional numeric captions reach the shared fitter without integer truncation',t=>{
  const h=harness(t),row=h.root.querySelector('.toolbar-numeric'),natural=202.46875;
  row.getBoundingClientRect=()=>({x:0,y:0,width:natural,height:24,right:natural,bottom:24});
  Object.defineProperties(row,{scrollWidth:{get:()=>Math.round(natural)},scrollHeight:{get:()=>24}});
  const original=h.app.toolbar_ui;let measured;
  h.app.toolbar_ui=request=>{if(request.type==='options_layout')measured=request;return original(request);};
  h.root.layoutComponent({width:800,height:36},'horizontal');
  assert.ok(measured.sizes[0][0]>=natural,'The caption and retained number editor must fit their complete intrinsic width');
  assert.deepEqual(h.actions,[]);
});

test('standalone slider resize hides and restores the shared readout without rebuilding its controls',t=>{
  const h=harness(t,true),original=h.app.toolbar_ui,layouts=[];
  let showValue=true;
  h.app.toolbar_ui=request=>{
    if(request.type==='slider_layout'){
      layouts.push(request);
      return {cap:{x:0,y:0,width:36,height:36},track:{x:36,y:0,width:Math.max(0,request.width-36),height:request.height},show_value:showValue};
    }
    if(request.type==='slider_readout')return {value:'5',unit:'px',metrics:{inset:4,gap:2,units_below:false}};
    return original(request);
  };
  const tile=h.tile();tile.slider_style.show_value=true;h.root.updateComponent(tile);
  const readout=h.root.querySelector('.toolbar-slider-readout'),cap=h.root.querySelector('.toolbar-slider-cap'),slider=h.root.querySelector('.number-slider');
  h.root.layoutComponent({width:180,height:36},'horizontal');assert.equal(readout.hidden,false);
  showValue=false;h.root.layoutComponent({width:100,height:36},'horizontal');assert.equal(readout.hidden,true);
  assert.equal(cap.getAttribute('aria-label'),'en:size');assert.equal(slider.getAttribute('aria-label'),'en:size');
  showValue=true;h.root.layoutComponent({width:180,height:36},'horizontal');assert.equal(readout.hidden,false);
  assert.equal(h.root.querySelector('.toolbar-slider-cap'),cap);assert.equal(h.root.querySelector('.number-slider'),slider);
  assert.ok(layouts.every(request=>request.slider_style.show_value),'fitting leaves the saved preference enabled');
  assert.deepEqual(h.actions,[],'fitting does not edit the value or saved preference');
});


test('checklists retain independent marks and dispatch the supplied layer action through toolbar context',t=>{
  const h=harness(t),value=h.tile(),items=[{label:'Ink {literal}',enabled:true,selected:true,action:{type:'layer',action:{op:'reference',id:3}}},{label:'Flats',enabled:true,selected:false,action:{type:'layer',action:{op:'reference',id:4}}}];
  value.component.options=[{Checklist:{id:'references',label:'Reference layers',items}}];h.root.updateComponent(value);
  const controls=h.root.querySelectorAll('input');assert.deepEqual(controls.map(c=>c.checked),[true,false]);controls[1].checked=true;controls[1].dispatch('change');
  assert.deepEqual(h.actions,[{type:'toolbar_edit',context:value.component.context,action:items[1].action}]);
  value.component.options[0].Checklist.items=items.map(item=>({...item,selected:true}));h.root.updateComponent(value);
  assert.deepEqual(h.root.querySelectorAll('input'),controls);assert.deepEqual(controls.map(c=>c.checked),[true,true]);
  assert.equal(controls[0].getAttribute('aria-label'),'Ink {literal}');
});


test('fixed sliders need no tile identity and cancel a captured edit exactly once',t=>{
  const h=harness(t,true,true);h.root.layoutComponent({width:147,height:48},'horizontal');
  assert.equal(h.root.dataset.tile,undefined);
  assert.equal(h.root.querySelector('.toolbar-slider-cap').hidden,true);
  const slider=h.root.querySelector('.number-slider');
  slider.dispatch('pointerdown',{pointerId:7,button:0,clientX:35,clientY:24});
  slider.dispatch('pointercancel',{pointerId:7});slider.dispatch('lostpointercapture',{pointerId:7});
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel']);
  assert.equal(h.root.querySelector('.toolbar-brush-preview'),null);
  slider.dispatch('pointerdown',{pointerId:8,button:0,clientX:35,clientY:24});
  slider.dispatch('pointerup',{pointerId:8});
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel','down','up']);
  assert.ok(h.root.querySelector('.toolbar-brush-preview'),'tap leaves the preview open');
  h.root.closeComponent();
  assert.equal(h.root.querySelector('.toolbar-brush-preview'),null);
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel','down','up']);
});


test('replacing an active slider publishes its replacement before synchronous cancellation refresh',t=>{
  const h=harness(t,true,true);h.root.layoutComponent({width:147,height:48},'horizontal');
  const old=h.root.querySelector('.number-slider');old.dispatch('pointerdown',{pointerId:7,button:0,clientX:35,clientY:24});
  const next=h.tile();next.component.context={type:'different'};
  h.onAction(action=>{if(action.type==='phone'&&action.action.phase==='cancel')h.root.updateComponent(next);});
  h.root.updateComponent(next);
  const sliders=h.root.querySelectorAll('.number-slider');
  assert.equal(sliders.length,1,'A synchronous cancellation publication cannot leave an unowned control');
  assert.notEqual(sliders[0],old);assert.ok(!h.root.contains(old));
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel']);
  sliders[0].dispatch('pointerdown',{pointerId:8,button:0,clientX:35,clientY:24});
  sliders[0].dispatch('pointerup',{pointerId:8});
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel','down','up']);
});

test('scaled slider motion reports widget coordinates to the shared contact gate',t=>{
  const h=harness(t,true,true);h.root.layoutComponent({width:147,height:48},'horizontal');
  const original=h.app.toolbar_ui;let motion;
  h.app.toolbar_ui=request=>{if(request.type==='slider_dragging')motion=request.delta;return original(request);};
  const slider=h.root.querySelector('.number-slider');
  slider.dispatch('pointerdown',{pointerId:7,button:0,clientX:35,clientY:24});
  slider.dispatch('pointermove',{pointerId:7,clientX:39,clientY:24});
  assert.deepEqual(motion,[3,0]);
  slider.dispatch('pointerup',{pointerId:7});
});

for(const fixed of [false,true])test(`disabled ${fixed?'fixed':'desktop'} sliders retain their displayed position and bookmarks`,t=>{
  const h=harness(t,true,fixed),value=h.tile();value.component.numeric.value=73;
  h.root.updateComponent(value);
  const slider=h.root.querySelector('.number-slider'),mark=h.root.querySelector('.toolbar-slider-mark'),fill=slider.value;
  const disabled=h.tile();disabled.component.numeric=null;disabled.component.context={type:'picker'};disabled.component.bookmarks=[];
  h.root.updateComponent(disabled);
  assert.equal(h.root.querySelector('.number-slider'),slider);assert.equal(slider.disabled,true);assert.equal(slider.value,fill);
  assert.equal(h.root.querySelector('.toolbar-slider-mark'),mark);
  h.root.updateComponent(disabled);assert.equal(h.root.querySelector('.number-slider'),slider);
  const restored=h.tile();restored.component.numeric.value=25;h.root.updateComponent(restored);
  assert.equal(h.root.querySelector('.number-slider'),slider);assert.equal(slider.disabled,false);assert.equal(slider.value,.25);
  restored.component.context={type:'other-drawing'};h.root.updateComponent(restored);
  assert.notEqual(h.root.querySelector('.number-slider'),slider);assert.deepEqual(h.actions,[]);
});

test('a slider first presented without a numeric value starts disabled at its minimum',t=>{
  const h=harness(t,true,true,true),slider=h.root.querySelector('.number-slider');
  assert.equal(slider.disabled,true);assert.equal(Number(slider.value),0);
  assert.equal(h.root.querySelector('.toolbar-slider-mark'),null);assert.deepEqual(h.actions,[]);
});

test('disabling an active slider keeps a newer synchronous publication',t=>{
  const h=harness(t,true,true),slider=h.root.querySelector('.number-slider');
  h.root.layoutComponent({width:147,height:48},'horizontal');
  slider.dispatch('pointerdown',{pointerId:7,button:0,clientX:35,clientY:24});
  const disabled=h.tile();disabled.component.numeric=null;disabled.component.context={type:'picker'};
  const newer=h.tile();newer.component.numeric.value=81;newer.component.context={type:'newer'};
  h.onAction(action=>{if(action.type==='phone'&&action.action.phase==='cancel')h.root.updateComponent(newer);});
  h.root.updateComponent(disabled);
  const sliders=h.root.querySelectorAll('.number-slider');assert.equal(sliders.length,1);
  assert.equal(sliders[0].disabled,false);assert.equal(sliders[0].value,.81);
  assert.deepEqual(h.actions.filter(a=>a.type==='phone').map(a=>a.action.phase),['down','cancel']);
});


test('brush preview header fade keeps the panel RGB at its transparent endpoint in both themes',async t=>{
  const h=harness(t,true),ui=h.app.toolbar_ui,computed=globalThis.getComputedStyle;let panel;
  h.app.toolbar_ui=request=>{const view=ui(request);return request.type==='slider_preview'?{...view,header_fade:18,header_fade_opacity:.8}:view;};
  globalThis.getComputedStyle=node=>({...computed(node),getPropertyValue:name=>{assert.equal(name,'--panel');return `  ${panel}  `;}});
  for(const [theme,color]of [['light','#fafafa'],['dark','#333333']]){
    panel=color;
    if(theme==='light')h.root.querySelector('.toolbar-slider-cap').click();else h.root.updateComponent(h.tile());
    await h.flush();const canvas=h.root.querySelector('.toolbar-brush-preview').querySelector('canvas'),gradient=canvas.gradients.at(-1);
    assert.deepEqual(gradient.bounds,[0,0,0,18]);assert.deepEqual(gradient.stops,[[0,color],[1,`${color}00`]],`${theme} Cairo-style alpha fade keeps both endpoints on the same panel RGB`);
  }
  assert.deepEqual(h.actions,[]);
});

test('toolbar option faces survive pen_range detail updates without rebuilding mid-scrub',t=>{
  const h=harness(t);
  h.root.layoutComponent({width:100,height:300},'vertical');
  const face=h.root.querySelector('.toolbar-number-face');
  assert.ok(face);
  const first=h.tile();
  Object.assign(first.component.options[0].Numeric,{description:'Brush width',inputs:['pressure'],pen_tooltip:'Pressure',pen_range:[10,40],dynamics:[]});
  h.root.updateComponent(first);
  const retained=h.root.querySelector('.toolbar-number-face');
  const second=h.tile();
  second.component.options[0].Numeric.value=24;
  Object.assign(second.component.options[0].Numeric,{description:'Brush width',inputs:['pressure'],pen_tooltip:'Pressure',pen_range:[12,80],dynamics:[]});
  h.root.updateComponent(second);
  assert.strictEqual(h.root.querySelector('.toolbar-number-face'),retained);
  assert.deepEqual(h.actions,[]);
});
