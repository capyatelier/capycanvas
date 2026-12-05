import {installSessionStoreFixture,sessionStoreFixtureSource} from './session-store-fixture.mjs';
import assert from "node:assert/strict";
import {mkdir,writeFile} from "node:fs/promises";
import {createDrawing} from './new-drawing-fixture.mjs';
import {readyCanvas} from './canvas-pixels-fixture.mjs';

export async function checkWorkspaceStartup({call, evaluate, settle}) {
  const baseUrl = await evaluate('location.href');
  const wait = async condition => {
    for (let n = 0; n < 600; n++) {
      try { if (await evaluate(`Boolean(${condition})`)) return; }
      catch (error) { if (!/navigated|context.*destroyed|Cannot find context/i.test(String(error))) throw error; }
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    throw Error(`Workspace startup timed out: ${condition}; ${await evaluate(`JSON.stringify({body:document.body.dataset,ready:window.layerApp?.state().workspace_ready,view:window.layerApp&&JSON.parse(layerApp.app.workspace_view()),probe:window.workspaceStartup,styles:[...document.querySelectorAll('#workspace > .chrome')].map(node=>({visibility:getComputedStyle(node).visibility,opacity:getComputedStyle(node).opacity,rect:node.getBoundingClientRect().toJSON()}))},(_,value)=>typeof value==='bigint'?String(value):value)`)}`);
  };
  for (const theme of ['light', 'dark']) for (const device of [
    {id:'desktop',mobile:false,width:1300,height:900,mark:'zen-looking-up'},
    {id:'mobile',mobile:true,width:390,height:844,zen:'bathing',mark:'zen-bathing'},
    {id:'mobile-landscape',mobile:true,width:844,height:390,zen:'sleeping',mark:'zen-sleeping'},
  ]) {
    const {mobile}=device;
    const preferences=JSON.stringify({version:1,theme,...device.zen&&{zen_icon:device.zen}});
    const scenarioUrl = new URL(baseUrl);
    scenarioUrl.hostname = `${theme}-${device.id}.localhost`;
    const url = scenarioUrl.href;
    await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:theme}]});
    await call('Emulation.setDeviceMetricsOverride',{width:device.width,height:device.height,deviceScaleFactor:1,mobile,screenWidth:device.width,screenHeight:device.height});
    const capture = async phase => {
      const directory = process.env.LAYER_TEST_ARTIFACTS || 'artifacts/ui/launch';
      await mkdir(directory,{recursive:true});
      const shot = await call('Page.captureScreenshot',{format:'png'});
      await writeFile(`${directory}/${theme}-${device.id}-${phase}.png`,Buffer.from(shot.data,'base64'));
    };
    const geometry=()=>evaluate("(()=>{const mark=document.querySelector('.launch-capy').getBoundingClientRect(),caption=document.querySelector('.launch-caption').getBoundingClientRect();const node=document.querySelector('.launch-caption'),style=getComputedStyle(node),context=document.createElement('canvas').getContext('2d');context.font=`${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;const ink=context.measureText(node.textContent),baseline=(parseFloat(style.lineHeight)-ink.fontBoundingBoxAscent-ink.fontBoundingBoxDescent)/2+ink.fontBoundingBoxAscent;return{mark:mark.toJSON(),caption:caption.toJSON(),inkTop:caption.y+baseline-ink.actualBoundingBoxAscent,width:innerWidth,height:innerHeight};})()");
    const checkGeometry=async early=>{
      const actual=await geometry(),copy=await evaluate('(()=>{const v=layerApp.app.bootstrap_view();return {size:v.launch_mark_size,fit:v.launch_mark_max_fraction,gap:v.launch_caption_gap,inkBottom:v.launch_mark.ink_bottom,icon:v.launch_mark.icon};})()');
      assert.equal(copy.icon,device.mark,'Bootstrap names the saved Zen capy');
      assert.deepEqual(await evaluate("(()=>{const mark=document.querySelector('.launch-capy');return {icon:mark.dataset.icon,visible:mark.checkVisibility({checkVisibilityCSS:true}),mask:getComputedStyle(mark).maskImage.includes(`/icons/layer-${mark.dataset.icon}-symbolic.svg`)};})()"),
        {icon:device.mark,visible:true,mask:true},'The cover shows the chosen capy');
      const size=Math.min(copy.size,copy.fit*Math.min(actual.width,actual.height));
      for(const value of [actual.mark.width,actual.mark.height])assert.ok(Math.abs(value-size)<.5,'The mark uses the shared fitted size');
      assert.ok(Math.abs(actual.mark.x+actual.mark.width/2-actual.width/2)<.5);
      assert.ok(Math.abs(actual.mark.y+actual.mark.height/2-actual.height/2)<.5);
      assert.ok(Math.abs(actual.inkTop-actual.mark.y-actual.mark.height*copy.inkBottom-copy.gap)<.5,'The caption ink follows the chosen mark with the shared gap');
      assert.ok(actual.caption.bottom<=actual.height,'The caption fits inside the window');
      for(const key of ['x','y','width','height'])assert.ok(Math.abs(actual.mark[key]-early.mark[key])<.5,'Bootstrap must not move or resize the pre-Wasm mark box');
    };
    const reveal=async phase=>{
      const duration=await evaluate('Number(layerApp.app.bootstrap_view().launch_reveal_ms)');
      const observation=await evaluate(`new Promise(resolve=>{const cover=document.querySelector('#gpu-notice');const observer=new MutationObserver(()=>{if(cover.dataset.launch==='leaving'){observer.disconnect();const begin=performance.now();function frame(now){const opacity=Number(getComputedStyle(cover).opacity);if(opacity>.5){requestAnimationFrame(frame);return;}resolve({hidden:cover.hidden,opacity,duration:parseFloat(getComputedStyle(cover).transitionDuration)*1000,elapsed:now-begin});}requestAnimationFrame(frame);}});observer.observe(cover,{attributes:true,attributeFilter:['data-launch']});workspaceStartup.release();})`);
      assert.equal(observation.hidden,false,'The cover remains mounted at half opacity');
      assert.ok(observation.opacity>0&&observation.opacity<1,'The full cover fades through a real intermediate opacity over the editor');
      assert.equal(observation.duration,duration,'CSS reveal timing matches shared Bootstrap');
      await capture(`${phase}-mid-reveal`);
      const directory=process.env.LAYER_TEST_ARTIFACTS||'artifacts/ui/launch';
      await writeFile(`${directory}/${theme}-${device.id}-${phase}-mid-reveal.json`,JSON.stringify(observation,null,2));
    };
    const onlyLaunch = async () => {
      const exposed = await evaluate(`(()=>{
        const cover=document.querySelector('#gpu-notice'),inert=[...document.querySelectorAll('[inert]')],probe=document.createElement('style'),exposed=[];
        const shown=node=>node.checkVisibility({checkOpacity:true,checkVisibilityCSS:true});
        probe.textContent='*{pointer-events:auto!important}';document.head.append(probe);for(const node of inert)node.inert=false;
        try{
          for(const node of document.querySelectorAll('dialog:modal,:popover-open,.document-transition'))if(shown(node))exposed.push({surface:node.id||node.className});
          const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);let text;
          while(text=walker.nextNode()){
            const owner=text.parentElement;
            if(!text.textContent.trim()||cover.contains(text)||!shown(owner))continue;
            const range=document.createRange();range.selectNodeContents(text);
            for(const r of range.getClientRects()){const x=r.x+r.width/2,y=r.y+r.height/2;if(r.width&&r.height&&x>=0&&y>=0&&x<innerWidth&&y<innerHeight&&owner.contains(document.elementFromPoint(x,y)))exposed.push({text:text.textContent.trim(),owner:owner.id||owner.className,z:getComputedStyle(owner).zIndex});}
          }
        }finally{for(const node of inert)node.inert=true;probe.remove();}
        return exposed;})()`);
      assert.deepEqual(exposed,[],'Only the capy and its delayed caption may appear over a healthy launch cover');
    };
    const awaitCaption = async phase => {
      const delay=await evaluate('Number(layerApp.app.bootstrap_view().launch_caption_delay_ms)');
      const before=await evaluate(`new Promise(resolve=>setTimeout(()=>resolve({elapsed:performance.now(),opacity:getComputedStyle(document.querySelector('.launch-caption')).opacity}),Math.max(0,${delay}-performance.now()-250)))`);
      assert.ok(before.elapsed<delay,'The caption is sampled before the shared delay');
      assert.equal(before.opacity,'0','Only the capy appears before the shared caption delay');
      await capture(`${phase}-before-caption`);
      await wait(`performance.now()>=${delay} && getComputedStyle(document.querySelector('.launch-caption')).opacity==='1'`);
    };
    const releaseCode = async phase => {
      await wait("window.workspaceStartup?.releaseCode && window.layerApp == null && document.querySelector('.launch-capy')?.getBoundingClientRect().width > 0");
      await wait(`document.body.dataset.theme === ${JSON.stringify(theme)}`);
      assert.equal(await evaluate("window.layerApp == null"),true,'The HTML cover appears before Wasm can initialize');
      assert.deepEqual(await evaluate("(()=>{const mark=document.querySelector('.launch-capy');return {icon:mark.dataset.icon??null,visible:mark.checkVisibility({checkVisibilityCSS:true}),mask:getComputedStyle(mark).maskImage};})()"),
        {icon:null,visible:false,mask:'none'},'No capy appears before Bootstrap names the chosen one');
      assert.equal(await evaluate("[...document.querySelectorAll('#workspace button,#workspace input,#workspace select,#workspace textarea,#workspace [tabindex],#workspace a[href]')].every(node=>node.closest('[inert]')!==null)"),true,'Raw HTML workspace controls are inert before Wasm initializes');
      assert.equal(await evaluate("document.querySelector('#gpu-notice').textContent.trim()"),'');
      assert.ok(await evaluate("(()=>{const b=document.querySelector('.launch-capy').getBoundingClientRect();return Math.abs(b.x+b.width/2-innerWidth/2)<2&&Math.abs(b.y+b.height/2-innerHeight/2)<2})()"),'The early mark box is centered in the full window');
      await capture(`${phase}-before-wasm`);
      await onlyLaunch();
      const early=await geometry();
      await evaluate('workspaceStartup.releaseCode()');
      return early;
    };
    await activateForReload(call);
    const {identifier} = await call('Page.addScriptToEvaluateOnNewDocument', {source:`
      localStorage.setItem('layer.preferences.v1',${JSON.stringify(preferences)});
      Object.defineProperty(navigator,'userAgentData',{value:{mobile:${mobile}},configurable:true});
      Object.defineProperty(navigator,'userAgent',{value:${JSON.stringify(mobile ? 'Android' : 'Desktop')},configurable:true});
      Object.defineProperty(navigator,'platform',{value:'Linux',configurable:true});
      const p=window.workspaceStartup={frames:[],release:null,traffic:[]};
      const held=new Promise(resolve=>{p.release=resolve});
      const codeHeld=new Promise(resolve=>{p.releaseCode=resolve});
      for(const name of ['compile','compileStreaming']){
        const compile=WebAssembly[name];
        WebAssembly[name]=async function(...args){const module=await compile.apply(this,args);await codeHeld;return module;};
      }
      import(new URL('./workspace-preload.js',location.href)).then(({workspaceStore})=>{
        const execute=workspaceStore.execute;
        workspaceStore.execute=async request=>{p.traffic.push(request);await held;return execute(request)};
      });
      function frame(){
        const visible=[...document.querySelectorAll('#workspace > .chrome,#workspace > .dock-group,#workspace > .collapsed-column,#phone-frame')]
          .some(node=>node.checkVisibility({checkOpacity:true,checkVisibilityCSS:true}))
          && document.querySelector('#gpu-notice').hidden;
        if(visible){
          const view=window.layerApp&&JSON.parse(layerApp.app.workspace_view());
          p.frames.push({ready:!!window.layerApp?.state().workspace_ready,name:view?.name,zen:window.layerApp?.state().workspace.zen_mode});
        }
        requestAnimationFrame(frame);
      }
      requestAnimationFrame(frame);
    `});
    try {
      await call('Page.navigate', {url});
      const initialGeometry=await releaseCode('initial');
      await wait('window.layerApp && workspaceStartup.release');
      await checkGeometry(initialGeometry);
      await awaitCaption('initial');
      assert.deepEqual(await evaluate('workspaceStartup.frames'), [], 'Slow storage must never expose a provisional workspace');
      assert.equal(await evaluate('layerApp.state().workspace_ready'), false);
      assert.equal(await evaluate("getComputedStyle(document.querySelector('.launch-caption')).opacity"),'1');
      assert.ok(await evaluate("(()=>{const b=document.querySelector('#gpu-notice').getBoundingClientRect();return b.x===0&&b.y===0&&b.width===innerWidth&&b.height===innerHeight})()"),'The launch cover fills the window after workspace measurement');
      await capture('initial-caption');
      await onlyLaunch();
      await reveal('initial');
      await wait('document.body.hasAttribute("data-workspace-ready") && workspaceStartup.frames.length');
      assert.deepEqual(await evaluate('workspaceStartup.frames[0]'), {ready:true,name:mobile?'Sketch':'Paint',zen:false});
      await capture('initial-revealed');
      await wait('layerApp.app.brush_ready()');
      await evaluate(`layerApp.dispatch({type:'workspace_manager',command:{type:'switch',id:'builtin:workspace:photographer'}})`);
      await wait('JSON.parse(layerApp.app.workspace_view()).name === "Photo" && !JSON.parse(layerApp.app.workspace_view()).busy');
      if(!mobile) {
        assert.equal(await evaluate(`layerApp.dispatch({type:'invoke',command:'zen_mode'});layerApp.app.workspace_observe();layerApp.app.workspace_tick();JSON.parse(layerApp.app.workspace_view()).dirty`),true,'Zen changes publish a dirty workspace before its asynchronous save');
      }
      await wait('!JSON.parse(layerApp.app.workspace_view()).dirty && !JSON.parse(layerApp.app.workspace_view()).busy && !JSON.parse(layerApp.app.workspace_view()).saving');
      await settle();
      await activateForReload(call);
      await call('Page.reload', {ignoreCache:true});
      const restoredGeometry=await releaseCode('restored');
      await wait('window.layerApp && workspaceStartup.release');
      await checkGeometry(restoredGeometry);
      await awaitCaption('restored');
      assert.deepEqual(await evaluate('workspaceStartup.frames'), [], 'Restart must keep the saved workspace hidden until adoption');
      await capture('restored-caption');
      await onlyLaunch();
      await reveal('restored');
      await wait('document.body.hasAttribute("data-workspace-ready") && workspaceStartup.frames.length');
      assert.deepEqual(await evaluate('workspaceStartup.frames[0]'), {ready:true,name:'Photo',zen:!mobile}, 'The first controls after restart belong to the saved workspace');
      assert.equal(await evaluate('layerApp.state().theme'), theme);
      await capture('restored-revealed');
      await wait('layerApp.app.brush_ready()');
    } finally {
      await call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
      await call('Emulation.setEmulatedMedia',{features:[]});
      await call('Emulation.clearDeviceMetricsOverride');
    }
  }
  await checkWorkspaceStartupFailure({call,evaluate,wait,settle},baseUrl);
  console.log('Workspace startup: desktop/mobile defaults and saved Photo/Zen first frames, saved capy poses, slow storage, light/dark');
}

async function checkWorkspaceStartupFailure({call,evaluate,wait,settle},baseUrl) {
  for(const theme of ['light','dark']) {
    const url=new URL(baseUrl);url.hostname=`storage-error-${theme}.localhost`;
    const {identifier}=await call('Page.addScriptToEvaluateOnNewDocument',{source:`
      localStorage.setItem('layer.preferences.v1',JSON.stringify({version:1,theme:${JSON.stringify(theme)}}));
      const failure=window.workspaceStorageFailure={allow:false,blockWrites:false};
      const installed=import(new URL('./workspace-preload.js',location.href)).then(({workspaceStore})=>{
        const execute=workspaceStore.execute;
        workspaceStore.execute=async request=>{if(failure.blockWrites&&!failure.allow&&JSON.parse(request).type==='commit')throw JSON.stringify({kind:'failed_write',message:'capy-test: workspace startup write failed'});return execute(request);};
      });
      for(const name of ['compile','compileStreaming']){const compile=WebAssembly[name];WebAssembly[name]=async function(...args){const module=await compile.apply(this,args);await installed;return module;};}
      const create=GPUDevice.prototype.createComputePipelineAsync;
      GPUDevice.prototype.createComputePipelineAsync=function(descriptor){const pipeline=create.call(this,descriptor);if(failure.held||!/^dry material compute_(?:coverage|color) operation=[0-9]+ contact=0x[0-9a-f]+ blended=(?:true|false)$/.test(descriptor.label))return pipeline;failure.held=true;return pipeline.then(value=>new Promise(resolve=>{failure.release=()=>resolve(value);}));};
    `});
    try {
      await activateForReload(call);
      await call('Page.navigate',{url:url.href});
      await wait(`location.hostname===${JSON.stringify(url.hostname)} && window.workspaceStorageFailure`);
      await wait('window.layerApp && layerApp.state().workspace_ready && workspaceStorageFailure.release');
      await evaluate("workspaceStorageFailure.blockWrites=true;layerApp.dispatch({type:'invoke',command:'zen_mode'});layerApp.app.workspace_observe()");
      await wait("window.layerApp && JSON.parse(layerApp.app.workspace_view())?.status?.error && document.querySelector('.workspace-status.error button:not([hidden])')");
      await settle();
      const point=await evaluate("(()=>{const n=document.querySelector('.workspace-status.error button:not([hidden])'),r=n.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return{x,y,hit:n.contains(document.elementFromPoint(x,y)),inert:!!n.closest('[inert]'),coverHidden:document.querySelector('#gpu-notice').hidden};})()");
      const directory=process.env.LAYER_TEST_ARTIFACTS||'artifacts/ui/launch';await mkdir(directory,{recursive:true});
      const capture=async phase=>{const shot=await call('Page.captureScreenshot',{format:'png'});await writeFile(`${directory}/${theme}-workspace-${phase}.png`,Buffer.from(shot.data,'base64'));};
      await capture('storage-failure');
      assert.equal(point.coverHidden,true,'An actionable workspace failure bypasses the unfinished launch cover');
      assert.equal(point.inert,false,'Workspace recovery controls are outside every inert subtree');
      assert.equal(point.hit,true,'The actual Retry button receives native pointer input');
      await evaluate('document.activeElement?.blur()');
      let focused=false;
      for(let n=0;n<160&&!focused;n++) {
        for(const type of ['keyDown','keyUp'])await call('Input.dispatchKeyEvent',{type,key:'Tab',code:'Tab',windowsVirtualKeyCode:9,modifiers:8});
        focused=await evaluate("document.activeElement===document.querySelector('.workspace-status.error button:not([hidden])')");
      }
      assert.equal(focused,true,'Native Shift+Tab navigation reaches the workspace Retry button');
      const saveAs=await evaluate("(()=>{const n=document.querySelector('.workspace-status.error .workspace-recovery'),r=n.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return{x,y,hit:n.contains(document.elementFromPoint(x,y)),inert:!!n.closest('[inert]')};})()");
      assert.equal(saveAs.inert,false);assert.equal(saveAs.hit,true,'Save As New receives native touch input');
      await call('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{id:83,x:saveAs.x,y:saveAs.y}]});
      await call('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
      await wait("document.querySelector('.workspace-form[open]') && JSON.parse(layerApp.app.workspace_view())?.prompt");
      assert.equal(await evaluate("JSON.parse(layerApp.app.workspace_view()).error"),null,'The shared form replaces the inline error');
      assert.equal(await evaluate("document.querySelector('#gpu-notice').hidden"),true,'The workspace form keeps the unfinished launch bypassed');
      await capture('save-as-form');
      for(const type of ['keyDown','keyUp'])await call('Input.dispatchKeyEvent',{type,key:'Tab',code:'Tab',windowsVirtualKeyCode:9});
      assert.equal(await evaluate("!!document.activeElement.closest('.workspace-form[open]')"),true,'Native Tab stays in the actionable workspace form');
      const cancel=await evaluate("(()=>{const n=document.querySelector('.workspace-form[open] footer button'),r=n.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return{x,y,hit:n.contains(document.elementFromPoint(x,y))};})()");
      assert.equal(cancel.hit,true);
      for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,x:cancel.x,y:cancel.y,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1});
      await wait("!JSON.parse(layerApp.app.workspace_view()).prompt && JSON.parse(layerApp.app.workspace_view()).status?.error");
      const retry=await evaluate("(()=>{const n=document.querySelector('.workspace-status.error button:not([hidden])'),r=n.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2};})()");
      await evaluate('workspaceStorageFailure.allow=true');
      for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,x:retry.x,y:retry.y,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1});
      await wait("JSON.parse(layerApp.app.workspace_view())?.ready && !JSON.parse(layerApp.app.workspace_view())?.status?.error");
      assert.equal(await evaluate("document.querySelector('.workspace-status').hidden"),true,'Successful Retry retires the failed workspace notice');
      assert.equal(await evaluate("document.querySelector('#gpu-notice').hidden"),false,'Clearing the failure restores the cover while the required brush remains held');
      await capture('retry-required-held');
      await evaluate('workspaceStorageFailure.release()');
      await wait("layerApp.app.brush_ready() && document.querySelector('#gpu-notice').hidden");
      await capture('retry-revealed');
    } finally {await call('Page.removeScriptToEvaluateOnNewDocument',{identifier});}
  }
}

// Delay real WebGPU validation promises at the browser boundary. The renderer,
// Wasm session, UI and actual GPU rendering continue to run unchanged.
export async function checkStagedStartup({ call, evaluate, settle, canvasPixels }) {
  const waitFor = async (condition, timeout = 25000) => {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      try { if (await (typeof condition === 'function' ? condition() : evaluate(`Boolean(${condition})`))) return; }
      catch (error) { if (!/navigated|context.*destroyed|Cannot find context/i.test(String(error))) throw error; }
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw Error('Staged startup timed out: ' + await evaluate("JSON.stringify({test:window.startupTest,documentTest:window.documentStartupTest,times:window.layerApp?.startupTimes,dialogs:[...document.querySelectorAll('dialog[open],#header details[open]')].map(node=>node.textContent.slice(0,350)),notice:document.querySelector('#gpu-notice')?.textContent})"));
  };
  const { identifier } = await call("Page.addScriptToEvaluateOnNewDocument", { source: `
    const p=window.startupTest={pipelines:[],held:null,required:false,requiredReleased:false};
    const requiredResolvers=[];
    for(const name of ['createRenderPipeline','createComputePipeline','createRenderPipelineAsync','createComputePipelineAsync']){
      const original=GPUDevice.prototype[name];
      GPUDevice.prototype[name]=function(descriptor){
        const times=window.layerApp?.startupTimes;
        p.pipelines.push({method:name,label:descriptor.label,time:performance.now(),canvas:times?.canvas,brush:times?.brush});
        let hold;
        const stage=descriptor.compute;
        if(['compute_coverage','compute_color'].includes(stage?.entryPoint)&&/^dry material compute_(?:coverage|color) operation=[0-9]+ contact=0x[0-9a-f]+ blended=(?:true|false)$/.test(descriptor.label)&&(p.contactGate||times?.brush==null)&&!p.requiredReleased){p.required=true;hold='required'}
        if(hold&&name.endsWith('Async')) return original.call(this,descriptor).then(pipeline=>{
          if(hold==='required'&&p.requiredReleased)return pipeline;
          return new Promise(resolve=>{
            p.held=hold;
            if(hold==='required'){
              requiredResolvers.push(()=>resolve(pipeline));
              p.release=()=>{p.requiredReleased=true;p.held=null;for(const release of requiredResolvers.splice(0))release()};
            }else p.release=()=>{p.held=null;resolve(pipeline)};
          });
        });
        return original.call(this,descriptor);
      };
    }
  ` });
  try {
    await evaluate("layerApp.dispatch({type:'invoke',command:'new_document'})");
    await evaluate(createDrawing({width:1600,height:1200,paper:'white',relief:0}));
    await waitFor("layerApp.app.brush_ready() && layerApp.app.document_park_ready()");
    await checkpointBeforeReload(evaluate);
    await activateForReload(call);
    await call("Page.reload", { ignoreCache: true });
    await waitFor("window.startupTest?.held === 'required'");
    assert.ok(await evaluate("(()=>{const c=layerApp.canvas,b=c.getBoundingClientRect(),s=getComputedStyle(c);return c.isConnected&&c.width>0&&c.height>0&&b.width>0&&b.height>0&&s.display!=='none'&&s.visibility!=='hidden'})()"),
      "The sized canvas remains mounted underneath the initial cover while a required job is held");
    assert.equal(await evaluate("layerApp.app.brush_ready()"), false,
      "An unresolved required pipeline promise must gate painting");
    assert.equal(await evaluate("layerApp.state().filter_load.pending"), false, "Bundled filters need no startup transaction");
    await waitFor("JSON.parse(layerApp.app.workspace_view())?.ready");
    assert.equal(await evaluate("layerApp.app.startup_progress()[2]"), false,
      "Workspace adoption must not wait for the startup filter library");
    assert.equal(await evaluate("document.querySelector('#gpu-notice').dataset.launch"), 'loading');
    await waitFor("getComputedStyle(document.querySelector('.launch-caption')).opacity === '1'");
    assert.ok(await evaluate("document.querySelector('.launch-caption').textContent.length > 0"));
    assert.equal(await evaluate("document.elementFromPoint(650,450).closest('#gpu-notice') !== null"), true,
      "The early cover blocks invisible workspace controls while the real canvas continues underneath");
    for (const [type,buttons] of [["mousePressed",1],["mouseReleased",0]]) {
      await call("Input.dispatchMouseEvent", {type,x:650,y:450,button:"left",buttons,clickCount:1,pointerType:"pen",force:buttons?0.7:0});
    }
    assert.equal(await evaluate("layerApp.state().commands.find(c=>c.id==='undo').enabled"), false);
    for (const type of ['keyDown','keyUp']) await call('Input.dispatchKeyEvent',{type,key:'Tab',code:'Tab',windowsVirtualKeyCode:9});
    assert.equal(await evaluate("document.activeElement?.closest('#workspace > :not(#gpu-notice)') != null"),false,
      "Covered native controls are inert to keyboard focus");
    await evaluate("startupTest.release()");
    await waitFor("layerApp.app.brush_ready() && document.querySelector('#gpu-notice').hidden");
    assert.equal(await evaluate("layerApp.app.canvas_presented()"),true,'Reveal follows an actual canvas submission');
    const blank = await canvasPixels();
    const directory = process.env.LAYER_TEST_ARTIFACTS || 'artifacts/ui/launch';
    await mkdir(directory,{recursive:true});
    const revealed = await call('Page.captureScreenshot',{format:'png'});
    await writeFile(`${directory}/staged-revealed.png`,Buffer.from(revealed.data,'base64'));
    assert.ok(blank.white > blank.total * 0.1, `The shared ready-frame reveal exposes actual presented paper: ${JSON.stringify(blank)}`);
    await evaluate("startupTest.contactGate=true;startupTest.requiredReleased=false;layerApp.dispatch({type:'select_brush',id:1})");
    await waitFor("startupTest.held === 'required'");
    assert.equal(await evaluate("document.querySelector('#gpu-notice').hidden"), true,
      "A later cold brush selection never restarts the completed window launch");
    for (const pointer of ["mouse", "touch", "pen"]) {
      const point = await evaluate(`(()=>{const b=document.querySelector('[data-command="settings"]').getBoundingClientRect();return{x:b.x+b.width/2,y:b.y+b.height/2};})()`);
      if (pointer === "touch") {
        await call("Input.dispatchTouchEvent", {type:"touchStart",touchPoints:[{id:1,...point}]});
        await new Promise(resolve => setTimeout(resolve, 70));
        await call("Input.dispatchTouchEvent", {type:"touchEnd",touchPoints:[]});
      } else {
        for (const type of ["mousePressed", "mouseReleased"]) {
          await call("Input.dispatchMouseEvent", {type,...point,button:"left",buttons:type==="mousePressed"?1:0,clickCount:1,pointerType:pointer});
        }
      }
      await waitFor("document.querySelector('#settings').open").catch(async error=>{
        const target=await evaluate(`(()=>{const button=document.querySelector('[data-command="settings"]'),point=${JSON.stringify(point)};return JSON.parse(JSON.stringify({pointer:${JSON.stringify(pointer)},rect:button.getBoundingClientRect().toJSON(),disabled:button.disabled,host_error:layerApp.state().host_error,session:layerApp.app.gpu_diagnostics().session,hit:document.elementFromPoint(point.x,point.y)?.closest("[data-command]")?.dataset.command,open:layerApp.state().settings_open,gpu:document.body.dataset.gpu,status:document.querySelector('#status').textContent},(_,value)=>typeof value==='bigint'?String(value):value))})()`);
        throw Error(error.message+'; Settings contact: '+JSON.stringify(target));
      });
      await evaluate("layerApp.dispatch({type:'close_settings'})");
      await settle();
    }
    const heldPan = await evaluate("layerApp.state().camera.translation");
    const panScale = await evaluate("layerApp.canvas.width/layerApp.canvas.getBoundingClientRect().width");
    assert.equal(await evaluate("document.activeElement?.dataset.command"), "settings", "Closing Preferences returns focus to its clicked button");
    await call("Input.dispatchKeyEvent", { type:"keyDown", key:" ", code:"Space", windowsVirtualKeyCode:32 });
    for (const [type, x, buttons] of [["mousePressed",600,1],["mouseMoved",660,1],["mouseReleased",660,0]]) {
      await call("Input.dispatchMouseEvent", { type, x, y:450, button:"left", buttons, clickCount:1 });
    }
    await call("Input.dispatchKeyEvent", { type:"keyUp", key:" ", code:"Space", windowsVirtualKeyCode:32 });
    await settle();
    assert.equal(await evaluate("layerApp.app.brush_ready()"), false);
    assert.deepEqual((await evaluate("layerApp.state().camera.translation")).map((v, i) => Math.round(v - heldPan[i])), [Math.round(60 * panScale), 0],
      "Space-drag pans the camera while the brush pipeline is compiling");
    const strokePixels=()=>canvasPixels({x:620,y:420,width:280,height:60,scale:1});
    const expectPainted=async(before,label)=>{
      let after;
      await waitFor(async()=>{after=await strokePixels();return after.white<before.white-50}).catch(async error=>{
        const state=await evaluate(`JSON.parse(JSON.stringify({pending:layerApp.app.canvas_work_pending(),park:layerApp.app.document_park_ready(),brush:layerApp.app.brush_ready(),undo:layerApp.state().commands.find(c=>c.id==='undo').enabled,session:layerApp.app.gpu_diagnostics().session},(_,value)=>typeof value==='bigint'?String(value):value))`);
        throw Error(label+': '+JSON.stringify({before,after,state})+'; '+error.message);
      });
    };
    const earlyBlank = await strokePixels();
    for (const [type,x] of [["mousePressed",650],["mouseMoved",750]]) {
      await call("Input.dispatchMouseEvent", {type,x,y:450,button:"left",buttons:1,clickCount:1,pointerType:"pen",force:0.7});
    }
    await settle();
    assert.equal(await evaluate("layerApp.app.brush_ready()"), false);
    assert.equal(await evaluate("layerApp.state().commands.find(c=>c.id==='undo').enabled"), false);
    assert.ok((await strokePixels()).white >= earlyBlank.white - 50,
      "A contact held before brush readiness deposits no ink");
    await evaluate("startupTest.release()");
    await waitFor("layerApp.app.brush_ready()");
    assert.equal(await evaluate("layerApp.app.brush_ready()"), true);
    for (const [type,x,buttons] of [["mouseMoved",850,1],["mouseReleased",850,0]]) {
      await call("Input.dispatchMouseEvent", {type,x,y:450,button:"left",buttons,clickCount:1,pointerType:"pen",force:buttons?0.7:0});
    }
    await settle();
    await expectPainted(earlyBlank,"Brush readiness replays the held contact as a complete stroke");
    await waitFor("layerApp.state().commands.find(c=>c.id==='undo').enabled", 5000);
    await evaluate("layerApp.dispatch({type:'invoke',command:'undo'})");
    await settle();
    assert.equal(await evaluate("layerApp.state().commands.find(c=>c.id==='undo').enabled"), false);
    let restored;
    await waitFor(async () => {
      restored = await strokePixels();
      return restored.white >= earlyBlank.white - 50;
    }).catch(error => { throw Error(`${error.message}; One Undo must restore presented pixels: ${JSON.stringify({earlyBlank,restored})}`); });
    assert.ok(restored.white >= earlyBlank.white - 50,
      `One Undo removes the whole contact, including samples received before readiness: ${JSON.stringify({earlyBlank,restored})}`);
    const before = await strokePixels();
    for (const [type, x, buttons] of [["mousePressed",650,1],["mouseMoved",850,1],["mouseReleased",850,0]]) {
      await call("Input.dispatchMouseEvent", { type, x, y:450, button:"left", buttons, clickCount:1 });
    }
    await settle();
    await expectPainted(before,"The current brush paints without warming unused shaders");
    await waitFor("layerApp.state().commands.find(c=>c.id==='undo').enabled", 5000);
    const panBefore = await evaluate("layerApp.state().camera.translation");
    await call("Input.dispatchMouseEvent", { type:"mouseWheel", x:650,y:450,deltaX:0,deltaY:40 });
    await settle();
    assert.notDeepEqual(await evaluate("layerApp.state().camera.translation"), panBefore,
      "Camera input works after required compilation");
    await waitFor("window.layerApp?.startupTimes.complete != null", 120000);
    const result = await evaluate("({times:layerApp.startupTimes,pipelines:startupTest.pipelines})");
    assert.ok(Object.values(result.times).every(Number.isFinite),'Every underlying startup stage retains its actual timestamp');
    assert.ok(result.times.brush <= result.times.complete,'Optional compilation completion cannot precede brush readiness');
    assert.ok(result.pipelines.every(p => p.method.endsWith('PipelineAsync')),
      'Every demanded startup and first-use pipeline uses asynchronous creation');
    assert.ok(result.pipelines.some(p => p.method === 'createComputePipelineAsync' && p.label === 'native SDR tile writeback'),
      'Demanded canonical writeback retains its asynchronous path');
    assert.ok(!result.pipelines.some(p => /layer mask paint/.test(p.label)),
      'Unused mask brushes retain their recipes');
    assert.ok(!result.pipelines.some(p => /transform pixels|transform mesh/.test(p.label)),
      'Unselected specialty tools and transforms stay cold after startup completes');
    const tools = [2,5,4,7,9,10,11,20,21,35,12,40,41,42,1];
    const toolPipelineCount=()=>evaluate("startupTest.pipelines.filter(p=>p.label!=='pointwise effect chain').length");
    const coldCount = result.pipelines.filter(p=>p.label!=='pointwise effect chain').length;
    const selectTools = async () => {
      for (const id of tools) {
        await evaluate(`layerApp.dispatch({type:'select_brush',id:${id}})`);
        await waitFor("layerApp.app.brush_ready() && !layerApp.app.shader_work_pending(false)");
      }
    };
    await selectTools();
    const demandedCount = await toolPipelineCount();
    assert.ok(demandedCount > coldCount, 'First selection compiles demanded recipes');
    await selectTools();
    assert.equal(await toolPipelineCount(), demandedCount,
      'Repeated demanded tools reuse ready pipelines');
    console.log("Staged startup: required input gates, cold unused tools and demanded reuse", result.times);
  } finally {
    await call("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    await evaluate("window.startupTest?.release?.()");
  }
  await checkFirstUse({ call, evaluate, waitFor });
  await checkLoadedDocument({ call, evaluate, waitFor });
  await checkCompilationFailure({ call, evaluate, waitFor, settle, canvasPixels });
  await checkCompilationFailure({ call, evaluate, waitFor, settle, canvasPixels }, "dry");
  await checkRecoveryGpuLoss({ call, evaluate, waitFor, settle, canvasPixels });
  await checkRecoveryGpuLoss({ call, evaluate, waitFor, settle, canvasPixels }, true);
}

// Cold first use must take the same asynchronous path even after startup has
// completed. A repeat insertion must reuse compilation rather than warm again.
async function checkFirstUse({call,evaluate,waitFor}) {
  await evaluate(`(()=>{
    const original=GPUDevice.prototype.createRenderPipelineAsync;
    window.firstUse={calls:0,held:false,restore(){GPUDevice.prototype.createRenderPipelineAsync=original;}};
    GPUDevice.prototype.createRenderPipelineAsync=function(descriptor){
      const promise=original.call(this,descriptor);
      if(descriptor.label!=='pointwise effect chain')return promise;
      firstUse.calls++;
      if(firstUse.calls!==1)return promise;
      return promise.then(pipeline=>new Promise(resolve=>{firstUse.held=true;firstUse.release=()=>resolve(pipeline);}));
    };
    layerApp.dispatch({type:'effect',action:{op:'insert',effect:'domain_warp'}});
  })()`);
  try {
    await waitFor('firstUse.held');
    assert.equal(await evaluate('layerApp.app.brush_ready()'),false);
    assert.equal(await evaluate('layerApp.app.startup_progress()[0]'),false);
    await evaluate("document.querySelector('#header details summary').click()");
    assert.equal(await evaluate("!!document.querySelector('#header details[open] button')"),true,'Menus still open during first-use compilation');
    await evaluate("document.querySelector('#header details[open]').open=false;firstUse.release()");
    await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready()');
    const count=await evaluate('firstUse.calls');
    await evaluate("layerApp.dispatch({type:'invoke',command:'undo'})");
    await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready()');
    await evaluate("layerApp.dispatch({type:'effect',action:{op:'insert',effect:'domain_warp'}})");
    await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready()');
    assert.equal(await evaluate('firstUse.calls'),count,'Repeated effects reuse their pipelines');
    const nextContact=await evaluate(`(()=>{
      layerApp.dispatch({type:'invoke',command:'undo'});
      const event={type:'pointer',id:998n,kind:'pen',button:'primary',position:[650,450]};
      const paint=layerApp.app.input({...event,phase:'down'}).paint;
      layerApp.app.input({...event,phase:'up'});return paint;
    })()`);
    assert.equal(nextContact,true,'A cached tool accepts a contact before the next post-undo frame');
    await waitFor('layerApp.app.document_park_ready()');
    console.log('Demand effects: cold first use stays asynchronous, gates rendering, preserves menus and reuses compiled variants');
  } finally {await evaluate('firstUse.release?.();firstUse.restore()');}
}

async function checkLoadedDocument({ call, evaluate, waitFor }) {
  await evaluate("layerApp.dispatch({type:'effect',action:{op:'insert',effect:'domain_warp'}})");
  await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready()');
  await checkpointBeforeReload(evaluate);
  await waitFor("(()=>{const v=JSON.parse(layerApp.app.workspace_view());return v.ready&&!v.busy&&!v.dirty&&!v.switcher_busy;})()");
  const savedLayers = await evaluate('layerApp.state().layers.map(layer=>layer.label)');
  const { identifier } = await call("Page.addScriptToEvaluateOnNewDocument", { source: `
    window.documentStartupTest={held:false,released:false};
    const releases=[];
    documentStartupTest.release=()=>{documentStartupTest.released=true;for(const release of releases.splice(0))release()};
    const create=GPUDevice.prototype.createRenderPipelineAsync,pop=GPUDevice.prototype.popErrorScope;
    let hold=false;
    GPUDevice.prototype.createRenderPipelineAsync=function(descriptor){
      if(!documentStartupTest.released&&descriptor.label==='pointwise effect chain')hold=true;
      return create.call(this,descriptor);
    };
    GPUDevice.prototype.popErrorScope=function(){
      const result=pop.call(this);if(!hold)return result;hold=false;
      return result.then(error=>{
        if(documentStartupTest.released)return error;
        return new Promise(resolve=>{documentStartupTest.held=true;releases.push(()=>resolve(error));});
      });
    };
  ` });
  try {
    await activateForReload(call);
    await call("Page.reload", { ignoreCache:true });
    await waitFor("window.documentStartupTest?.held");
    assert.equal(await evaluate("layerApp.app.canvas_presented()"), true);
    assert.notDeepEqual(await evaluate('layerApp.state().layers.map(layer=>layer.label)'), savedLayers,
      "Restored document layers remain private until their filters validate");
    await evaluate("documentStartupTest.release()");
    await waitFor("window.layerApp?.app.brush_ready() && layerApp.state().layers.length===3");
    assert.equal(await evaluate("layerApp.state().layers.length"), 3);
    assert.deepEqual(await evaluate('layerApp.state().layers.map(layer=>layer.label)'), savedLayers);
    await waitFor("(()=>{const v=JSON.parse(layerApp.app.workspace_view());return v.ready&&!v.busy&&!v.dirty&&!v.switcher_busy;})()");
    console.log("Staged startup: loaded domain-warp filter prepared before current brush passed");
  } finally {
    await call("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    await evaluate("window.documentStartupTest?.release?.()");
  }
}

async function checkCompilationFailure({call,evaluate,waitFor,settle,canvasPixels}, target="writeback") {
  await evaluate(`(()=>{const layer=layerApp.state().layers.find(layer=>layer.adjustment_effect);if(layer)layerApp.dispatch({type:'effect',action:{op:'set',layer:BigInt(layer.id),key:'animate',value:{kind:'toggle',value:true}}});})()`);
  const {identifier}=await call('Page.addScriptToEvaluateOnNewDocument',{source:`
    window.compilationFailureTest={rejected:false};
    const create=GPUDevice.prototype.createComputePipelineAsync;
    GPUDevice.prototype.createComputePipelineAsync=function(descriptor){
      if((${JSON.stringify(target)}==='dry'?descriptor.label?.startsWith('dry material '):descriptor.label==='native SDR tile writeback')&&!compilationFailureTest.rejected){
        compilationFailureTest.label=descriptor.label;
        compilationFailureTest.rejected=true;
        return Promise.reject(new GPUPipelineError('injected startup compiler failure',{reason:'validation'}));
      }
      return create.call(this,descriptor);
    };
  `});
  try {
    await checkpointBeforeReload(evaluate);
    await activateForReload(call);
    await call('Page.reload',{ignoreCache:true});
    await waitFor("window.compilationFailureTest?.rejected && document.body.dataset.gpu==='unavailable'");
    const notice = await evaluate("document.querySelector('#gpu-notice').textContent");
    const label = await evaluate("compilationFailureTest.label");
    assert.ok(notice.includes(label), `Exact failed variant remains visible: ${notice}`);
    assert.match(notice, /injected startup compiler failure/);
    if(target === "dry") assert.match(label, /dry material .* operation=\d+ contact=0x[0-9a-f]+/i);
    assert.equal(await evaluate('layerApp.startupTimes.brush'),null);
    assert.equal(await evaluate('layerApp.startupTimes.complete'),null);
    // The failed candidate never publishes a pipeline or starts a stroke. GPU
    // replacement owns a fresh queue and may recover without a page reload.
    await evaluate('layerApp.restartGpu()');
    await waitFor('window.layerApp?.app.brush_ready()', 55000);
    assert.equal(await evaluate('layerApp.app.brush_ready()'),true);
    const dismissRecovery = async () => {
      const recovery = await evaluate("(()=>{const dialog=document.querySelector('dialog[open]');if(!dialog)return null;if(!dialog.textContent.includes('Recovery storage needs attention'))throw Error(dialog.textContent);const button=[...dialog.querySelectorAll('button')].find(button=>button.textContent==='Later');const bounds=button.getBoundingClientRect();return{x:bounds.x+bounds.width/2,y:bounds.y+bounds.height/2};})()");
      if (recovery) {
        for (const type of ['mousePressed','mouseReleased']) {
          await call('Input.dispatchMouseEvent',{type,...recovery,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1});
        }
        await waitFor("!document.querySelector('dialog[open]')");
      }
    };
    await evaluate("window.startupRecovery={settled:false,error:null};layerApp.documents.startRecovery().then(()=>startupRecovery.settled=true,error=>{startupRecovery.error=String(error);startupRecovery.settled=true});undefined");
    const recoveryDeadline = Date.now() + 55000;
    while (!await evaluate('startupRecovery.settled')) {
      await waitFor("startupRecovery.settled || !!document.querySelector('dialog[open]')", Math.max(1,recoveryDeadline-Date.now()));
      await dismissRecovery();
    }
    assert.equal(await evaluate('startupRecovery.error'), null);
    await dismissRecovery();
    const animation = await evaluate("(()=>{const layer=layerApp.state().layers.find(layer=>layer.adjustment_effect);return layer?{layer:String(layer.id),moving:layerApp.app.canvas_work_pending(),complete:layerApp.app.startup_progress()[2]}:null;})()");
    if (animation) {
      assert.equal(animation.moving, true, 'The restored animated drawing continues producing canvas frames');
      await evaluate(`layerApp.dispatch({type:'effect',action:{op:'set',layer:BigInt(${JSON.stringify(animation.layer)}),key:'animate',value:{kind:'toggle',value:false}}})`);
    }
    await waitFor('layerApp.app.brush_ready()');
    await waitFor('!layerApp.app.canvas_work_pending()');
    await settle();
    const before = await canvasPixels();
    const point=await evaluate(`(()=>{const c=layerApp.state().camera,r=layerApp.canvas.getBoundingClientRect(),a=c.work_area;return{x:r.x+(a[0]+a[2]/2)*r.width/c.viewport[0],y:r.y+(a[1]+a[3]*${target==='dry' ? .65 : .4})*r.height/c.viewport[1]};})()`);
    for (const [type,dx,buttons] of [["mousePressed",-75,1],["mouseMoved",75,1],["mouseReleased",75,0]]) {
      await call("Input.dispatchMouseEvent", {type,x:point.x+dx,y:point.y,button:"left",buttons,clickCount:1,pointerType:"pen",force:buttons?0.7:0});
    }
    await settle();
    const after = await canvasPixels();
    assert.ok(after.white < before.white - 50,
      `The recovered brush paints after demanded readiness: ${JSON.stringify({before,after})}`);
    const deadline = Date.now() + 55000;
    while (!await evaluate('layerApp.startupTimes.complete != null')) {
      await waitFor("layerApp.startupTimes.complete != null || !!document.querySelector('dialog[open]')", Math.max(1,deadline-Date.now()));
      await dismissRecovery();
    }
    console.log('Staged startup: async compute rejection gates input, reports its label, and canvas restart recovers');
  } finally {
    await call('Page.removeScriptToEvaluateOnNewDocument',{identifier});
  }
}

async function checkRecoveryGpuLoss({call,evaluate,waitFor,settle}, suspensionThrows=false) {
  const presentedPixels = async () => {
    await waitFor("document.querySelector('#gpu-notice').hidden");
    await readyCanvas({evaluate,settle});
    const clip=await evaluate("(()=>{const c=layerApp.state().camera,r=layerApp.canvas.getBoundingClientRect(),a=c.work_area;return{x:r.x+(a[0]+a[2]/2)*r.width/c.viewport[0]-8,y:r.y+(a[1]+a[3]/2)*r.height/c.viewport[1]-8,width:16,height:16,scale:1};})()");
    const shot=await call('Page.captureScreenshot',{format:'png',clip});
    return evaluate(`(async()=>{const image=new Image();image.src=${JSON.stringify('data:image/png;base64,'+shot.data)};await image.decode();const canvas=document.createElement('canvas');canvas.width=image.width;canvas.height=image.height;const context=canvas.getContext('2d',{willReadFrequently:true});context.drawImage(image,0,0);return Array.from(context.getImageData(0,0,canvas.width,canvas.height).data);})()`);
  };
  const click = async expression => {
    const point = await evaluate(`(()=>{const button=${expression};if(!button||button.disabled)throw Error('Recovery control unavailable');const r=button.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return{x,y,visible:r.left>=0&&r.top>=0&&r.right<=innerWidth&&r.bottom<=innerHeight,hit:button.contains(document.elementFromPoint(x,y))};})()`);
    assert.equal(point.visible,true,'Recovery control remains within the viewport');
    assert.equal(point.hit,true,'Recovery control receives native pointer input');
    for(const type of ['mousePressed','mouseReleased']) {
      await call('Input.dispatchMouseEvent',{type,...point,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1});
    }
  };
  await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready() && !layerApp.documents.busy()');
  await evaluate('layerApp.documents.startRecovery()');
  const count = await evaluate('layerApp.app.document_tabs(0).tabs.length');
  await evaluate("layerApp.dispatch({type:'invoke',command:'new_document'})");
  await evaluate(createDrawing());
  await waitFor(`layerApp.app.document_tabs(0).tabs.length===${count+1} && layerApp.app.brush_ready() && layerApp.app.document_park_ready()`);
  const invoke = async command => {
    await waitFor(`layerApp.state().commands.some(row=>row.id===${JSON.stringify(command)}&&row.enabled)`);
    await evaluate(`layerApp.dispatch({type:'invoke',command:${JSON.stringify(command)}})`);
  };
  await invoke('fill');
  await evaluate("layerApp.dispatch({type:'set_tool_setting',id:'grain_depth',value:0})");
  assert.equal(await evaluate("layerApp.state().tool_settings.find(row=>row.id==='grain_depth').value"),0,'The byte-reference fixture uses a solid fill without authored paper texture');
  await invoke('brush');
  for(const command of ['add_layer','select_all'])await invoke(command);
  await evaluate("layerApp.dispatch({type:'set_color',rgba:[.1,.3,.9,1]})");
  await invoke('fill_selection');
  await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready() && !layerApp.app.canvas_work_pending()');
  await invoke('deselect');
  await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready() && !layerApp.app.canvas_work_pending()');
  await settle();
  const expectedPixels = await presentedPixels();
  const directory = process.env.LAYER_TEST_ARTIFACTS || 'artifacts/ui/launch';
  await mkdir(directory,{recursive:true});
  const beforeCheckpoint = await call('Page.captureScreenshot',{format:'png'});
  await writeFile(`${directory}/recovery-${suspensionThrows?'suspend-error':'normal'}-before-checkpoint.png`,Buffer.from(beforeCheckpoint.data,'base64'));
  assert.ok(expectedPixels.every((value,index)=>index%4!==0||expectedPixels[index+2]>expectedPixels[index+1]&&expectedPixels[index+1]>value&&expectedPixels[index+2]-value>100),'The drawing interior is blue before checkpointing');
  const expectedLayers = await evaluate("layerApp.state().layers.map(({label})=>label)");
  await checkpointBeforeReload(evaluate);
  await installSessionStoreFixture(evaluate);
  const seed = await evaluate(`(async()=>{
    const prior=[];
    for(const {manifest} of await sessionStoreFixture.windows()) {
      if(!manifest)continue;
      const failed=new Set([...manifest.blocked,...manifest.restoring.map(ticket=>ticket.id)].map(String));
      for(const drawing of manifest.drawings.filter(drawing=>failed.has(String(drawing.id)))) {
        prior.push({key:drawing.key,record:await sessionStoreFixture.snapshot(drawing.key),files:await sessionStoreFixture.files(drawing.key)});
      }
    }
    const key='capy-test-gpu-loss-'+crypto.randomUUID(),origin='zz-capy-test-gpu-loss-'+crypto.randomUUID();
    const tabs=layerApp.app.document_tabs(0),identity=Math.max(...tabs.tabs.map(tab=>Number(tab.id)))+1024;
    await sessionStoreFixture.copy(layerApp.app.session_binding(tabs.selected,null),key);
    const store=await layerApp.app.open_session_window(origin);if(!store)throw Error('Private fixture window is busy');
    try{await store.publish({generation:1,drawings:[{id:identity,key}],active:identity,clean_exit:false,restoring:[],blocked:[]});}finally{store.free();}
    return {key,origin,identity,record:await sessionStoreFixture.snapshot(key),files:await sessionStoreFixture.files(key),resources:await sessionStoreFixture.files(key,true),prior};
  })()`);
  const {identifier} = await call('Page.addScriptToEvaluateOnNewDocument',{source:`${sessionStoreFixtureSource};(()=>{
    let current;
    const requestAdapter=navigator.gpu.requestAdapter.bind(navigator.gpu);let requests=0;
    navigator.gpu.requestAdapter=(...args)=>{requests++;return requestAdapter(...args)};
    Object.defineProperty(window,'layerApp',{configurable:true,get:()=>current,set:value=>{
      current=value;
      const app=value.app,prepare=app.prepare_session_restart.bind(app),failure=app.gpu_failure.bind(app),suspend=app.suspend_gpu.bind(app);
      const state=window.recoveryGpuLoss={attempts:0,adapterRequests:()=>requests,restore(){app.prepare_session_restart=prepare;app.gpu_failure=failure;app.suspend_gpu=suspend;navigator.gpu.requestAdapter=requestAdapter;},resumeFailure(){app.gpu_failure=failure;app.suspend_gpu=suspend;}};
      app.prepare_session_restart=(...args)=>{
        if(args[0]===${JSON.stringify(seed.key)}){
          state.attempts++;
          if(state.attempts===1)return Promise.reject(Error('capy-test: transient recovery open failure'));
        }
        return prepare(...args);
      };
    }});
  })()`});
  try {
    await activateForReload(call);
    const previous = await evaluate('performance.timeOrigin');
    await call('Page.reload',{ignoreCache:true});
    const recoveryDeadline=Date.now()+90000;
    let skipped=0;
    for(;;) {
      await waitFor(`performance.timeOrigin!==${previous} && window.recoveryGpuLoss && (recoveryGpuLoss.attempts===1 || !!document.querySelector('dialog[open]'))`,Math.max(1,recoveryDeadline-Date.now()));
      if(await evaluate('recoveryGpuLoss.attempts===1'))break;
      assert.ok(skipped++<seed.prior.length,'Only known interrupted fixture entries may be left for later');
      assert.match(await evaluate("document.querySelector('dialog[open]').textContent"),/Recovery storage needs attention/);
      await click("[...document.querySelectorAll('dialog[open] footer button')].find(button=>button.textContent==='Later')");
      await waitFor("!document.querySelector('dialog[open]')",Math.max(1,recoveryDeadline-Date.now()));
    }
    await waitFor("!!document.querySelector('dialog[open]')");
    assert.match(await evaluate("document.querySelector('dialog[open]').textContent"),/capy-test: transient recovery open failure/);
    assert.ok(await evaluate("[...document.querySelectorAll('dialog[open] footer button')].length===3 && [...document.querySelectorAll('dialog[open] footer button')].every(button=>!button.disabled)"));
    await evaluate("layerApp.app.gpu_failure=()=> 'capy-test: GPU stopped during recovery'");
    if(suspensionThrows)await evaluate("layerApp.app.suspend_gpu=()=>{throw Error('capy-test: secondary recovery suspension failure')}");
    await waitFor("document.body.dataset.gpu==='unavailable'");
    assert.match(await evaluate("document.querySelector('#gpu-notice').textContent"),/capy-test: GPU stopped during recovery/);
    assert.equal(await evaluate('layerApp.app.gpu_ready()'),suspensionThrows,
      'Failed suspension leaves the backend ready while the host has stopped');
    if(suspensionThrows)assert.match(await evaluate("document.querySelector('#gpu-notice').textContent"),/capy-test: GPU stopped during recovery.*capy-test: secondary recovery suspension failure/s);
    await click("document.querySelector('dialog[open] footer .suggested-action')");
    await waitFor("!document.querySelector('dialog[open]')");
    for(let poll=0;poll<10;poll++) {
      await new Promise(resolve=>setTimeout(resolve,25));
      assert.equal(await evaluate('recoveryGpuLoss.attempts'),1,'Retry waits for GPU readiness before reopening');
      assert.equal(await evaluate("!!document.querySelector('dialog[open]')"),false,'A second recovery modal must not obscure Restart');
    }
    const saved = await evaluate(`(async()=>({record:await sessionStoreFixture.snapshot(${JSON.stringify(seed.key)}),files:await sessionStoreFixture.files(${JSON.stringify(seed.key)})}))()`);
    assert.deepEqual(saved,{record:seed.record,files:seed.files},'GPU loss and Retry preserve the original failed copy exactly');
    if(suspensionThrows) {
      const requests=await evaluate('recoveryGpuLoss.adapterRequests()');
      await click("[...document.querySelectorAll('#gpu-notice button')].find(button=>button.textContent==='Restart canvas')");
      assert.equal(await evaluate('recoveryGpuLoss.adapterRequests()'),requests,'Failed cleanup must not request another GPU');
      assert.equal(await evaluate("document.body.dataset.gpu"),'unavailable');
      assert.match(await evaluate("document.querySelector('#gpu-notice').textContent"),/capy-test: secondary recovery suspension failure/);
      assert.doesNotMatch(await evaluate("document.querySelector('#gpu-notice').textContent"),/GPU is already attached/);
    }
    await evaluate('recoveryGpuLoss.resumeFailure()');
    await click("[...document.querySelectorAll('#gpu-notice button')].find(button=>button.textContent==='Restart canvas')");
    await waitFor("document.body.dataset.gpu==='ready' && recoveryGpuLoss.attempts===2",90000);
    await evaluate('layerApp.documents.startRecovery()');
    await waitFor(`layerApp.app.document_tabs(0).tabs.some(tab=>String(tab.id)===${JSON.stringify(String(seed.identity))}) && layerApp.app.document_park_ready()`,90000);
    await evaluate(`layerApp.documents.select(BigInt(${JSON.stringify(String(seed.identity))}))`);
    await waitFor('layerApp.app.brush_ready() && layerApp.app.document_park_ready() && !layerApp.app.canvas_work_pending()',90000);
    await settle();
    assert.deepEqual(await evaluate("layerApp.state().layers.map(({label})=>label)"),expectedLayers,'Successful Retry adopts the actual saved layer stack');
    assert.deepEqual(await presentedPixels(),expectedPixels,'Successful Retry presents the original filled drawing pixels exactly');
    const transferred = await evaluate(`(async()=>{
      const origin=(await sessionStoreFixture.windows()).find(window=>window.key===${JSON.stringify(seed.origin)});
      return {drawings:origin?.manifest?.drawings??[],resources:await sessionStoreFixture.files(${JSON.stringify(seed.key)},true)};
    })()`);
    assert.deepEqual(transferred.drawings,[],'Successful adoption transfers sole manifest ownership');
    assert.deepEqual(transferred.resources,seed.resources,'Adoption retains the immutable authored resources');
    for(const prior of seed.prior) {
      const retained=await evaluate(`(async()=>({record:await sessionStoreFixture.snapshot(${JSON.stringify(prior.key)}),files:await sessionStoreFixture.files(${JSON.stringify(prior.key)})}))()`);
      assert.deepEqual(retained,{record:prior.record,files:prior.files},'Later keeps known interrupted fixture copies unchanged');
    }
    console.log('Staged startup: recovery Retry exits modal during GPU loss, preserves bytes and restores after Restart', {suspensionThrows});
  } finally {
    await call('Page.removeScriptToEvaluateOnNewDocument',{identifier});
    await evaluate('window.recoveryGpuLoss?.restore()');
  }
}

async function checkpointBeforeReload(evaluate) {
  await evaluate('layerApp.documents.startRecovery()');
  await installSessionStoreFixture(evaluate);
  await evaluate('sessionStoreFixture.checkpoint()');
}

async function activateForReload(call) {
  // Reloading an untouched fixture can race a workspace lease/switcher task.
  // Give Chrome a trusted contact so its ordinary beforeunload prompt can be
  // handled by the harness, rather than emitting a blocked-prompt diagnostic.
  for (const type of ['mousePressed','mouseReleased']) {
    await call('Input.dispatchMouseEvent',{type,x:1,y:1,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1});
  }
}
