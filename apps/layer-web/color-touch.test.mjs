import assert from 'node:assert/strict';
import test from 'node:test';

const listeners=new Map();
globalThis.window={addEventListener:(type,f)=>listeners.set(type,f),removeEventListener:type=>listeners.delete(type)};
globalThis.devicePixelRatio=2;
const {colorTouchInput}=await import('./panel-touch.js');

function harness(claimAt=2) {
  const inputs=[],changes=[];let active=0;
  const app={input(input){inputs.push(input);if(input.phase==='down')active++;if(['up','cancel'].includes(input.phase))active--;return {handled:active>=claimAt,change:{regions:1}};}};
  const touches=colorTouchInput({app,applyChange:change=>changes.push(change),wake(){}});
  const event=(type,pointerId,x=10,pointerType='touch')=>({type,pointerId,pointerType,clientX:x,clientY:5,timeStamp:1.5});
  return {inputs,changes,touches,event};
}

test('touches that start inside a wheel are forwarded with physical positions and nanosecond times',()=>{
  const h=harness();
  assert.equal(h.touches.route(h.event('pointerdown',1,10,'mouse'),true),false);
  assert.equal(h.touches.route(h.event('pointerdown',2),false),false);
  assert.equal(h.touches.route(h.event('pointermove',2),true),false,'a touch that started outside stays native');
  assert.equal(h.inputs.length,0);
  assert.equal(h.touches.route(h.event('pointerdown',3),true),false);
  assert.deepEqual(h.inputs[0],{type:'color_touch',surface:h.inputs[0].surface,id:3,phase:'down',position:[20,10],time_ns:1500000});
  assert.equal(h.changes.length,1);
});

test('a claimed gesture keeps every contact until the last one lifts',()=>{
  const h=harness();
  h.touches.route(h.event('pointerdown',1),true);
  assert.equal(h.touches.route(h.event('pointerdown',2,40),true),true);
  assert.equal(h.touches.route(h.event('pointerup',1),false),true,'lifting one finger stays claimed');
  assert.equal(h.touches.route(h.event('pointerup',2,40),false),true);
  assert.equal(h.touches.route(h.event('pointerdown',4),true),false,'the next gesture starts unclaimed');
});

test('window blur and disposal cancel forwarded contacts',()=>{
  const h=harness();
  h.touches.route(h.event('pointerdown',1),true);
  listeners.get('blur')();
  assert.deepEqual(h.inputs.at(-1).phase,'cancel');
  assert.equal(h.touches.route(h.event('pointermove',1),true),false);
  h.touches.route(h.event('pointerdown',5),true);
  h.touches.dispose();
  assert.equal(h.inputs.at(-1).id,5);
  assert.equal(h.inputs.at(-1).phase,'cancel');
});

test('two colour bubbles keep their originating surfaces and cancel at the last usable point',()=>{
  const h=harness();
  h.touches.route(h.event('pointerdown',1,12),true,{surface:101});
  h.touches.route(h.event('pointerdown',2,42),true,{surface:202});
  h.touches.route(h.event('pointerdown',3,5),true,{surface:303});
  h.touches.route({...h.event('pointercancel',1,NaN),timeStamp:7},false,{surface:202});
  h.touches.route({...h.event('lostpointercapture',3,0),timeStamp:7.5},false);
  listeners.get('blur')({timeStamp:8});
  assert.deepEqual(h.inputs.map(({surface,id,phase,position,time_ns})=>[surface,id,phase,position,time_ns]),[
    [101,1,'down',[24,10],1500000],[202,2,'down',[84,10],1500000],[303,3,'down',[10,10],1500000],
    [101,1,'cancel',[24,10],7000000],[303,3,'cancel',[10,10],7500000],[202,2,'cancel',[84,10],8000000]]);
  h.touches.dispose();
});

test('Layers keeps immediate inputs native and captures the claimed rows through re-targeting and cancellation',async()=>{
  const {layerTouchInput}=await import('./panel-touch.js');
  const handlers=new Map(), captured=new Set(), events=[];
  const list={addEventListener:(type,fn)=>handlers.set(type,fn),removeEventListener:type=>handlers.delete(type),
    setPointerCapture:id=>captured.add(id),hasPointerCapture:id=>captured.has(id),releasePointerCapture:id=>captured.delete(id)};
  let nativeCancels=0;
  const touches=layerTouchInput({list,rowAt:t=>t.row,app:{input:e=>{events.push(e);return {handled:e.id===2&&e.phase==='down'};}},
    applyChange(){},wake(){},cancelNative(){nativeCancels++;}});
  const fire=(type,id,x,row,input=false)=>{
    const e={type,pointerId:id,pointerType:'touch',clientX:x,clientY:5,timeStamp:10+id,cancelable:true,
      target:{row,closest:()=>input},preventDefault(){this.prevented=true;},stopImmediatePropagation(){this.stopped=true;}};
    handlers.get(type)(e);return e;
  };
  fire('pointerdown',7,2,44,true);assert.equal(events.length,0);
  assert.ok(!fire('pointerdown',1,10,11).prevented);
  assert.ok(fire('pointerdown',2,20,22).stopped);
  assert.equal(nativeCancels,1);assert.deepEqual([...captured],[1,2]);
  assert.ok(fire('touchmove',1,4,44).prevented);
  fire('pointermove',1,30,22);
  const last=fire('pointerup',1,NaN,99);
  assert.ok(last.prevented);assert.deepEqual(events.at(-1).position,[60,10]);assert.equal(events.at(-1).row,11);
  assert.deepEqual([...captured],[2]);
  assert.ok(fire('click',1,30,22).stopped);
  handlers.get('lostpointercapture')({target:list,pointerId:2,timeStamp:54});
  assert.deepEqual([events.at(-1).phase,events.at(-1).row,events.at(-1).time_ns],['cancel',22,54000000]);
  assert.deepEqual([...captured],[]);
  assert.ok(!fire('touchmove',1,4,44).prevented);
  touches.dispose();
});
