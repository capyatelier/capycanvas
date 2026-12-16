import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const prebuilt = process.argv.find(arg => arg.startsWith('--site='))?.slice('--site='.length);
const captureDir = process.argv.find(arg => arg.startsWith('--captures='))?.slice('--captures='.length);
const out = prebuilt || join(target, 'edit-last-stroke-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});
if (captureDir) await mkdir(captureDir, {recursive: true});

const types = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.wasm': 'application/wasm',
  '.json': 'application/json',
  '.webmanifest': 'application/manifest+json',
};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch {
    response.writeHead(404).end();
  }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const workers = [];
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {
  timeout: 120000,
  onEvent: event => {
    if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error') {
      cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
    }
    if (event.method === 'Target.attachedToTarget' && event.params.targetInfo.type === 'worker') {
      workers.push(event.params.targetInfo.title);
    }
  },
});

const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const tap = async (x, y) => {
  await mouse({type: 'mouseMoved', x, y, pointerType: 'mouse'});
  await sleep(60);
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
  await sleep(60);
  await mouse({type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
};

const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(100);
  }
  throw new Error(`timeout: ${step}`);
};

const nodeBox = (selectorExpr) => cdp.evaluate(`(() => {
  const el = ${selectorExpr};
  if (!el) return null;
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  return {x: r.left, y: r.top, w: r.width, h: r.height, cx: r.left + r.width / 2, cy: r.top + r.height / 2, label: el.getAttribute('aria-label') || ''};
})()`);

const captureInkCount = async (region) => {
  const {data} = await cdp.call('Page.captureScreenshot', {format: 'png'});
  const count = await cdp.evaluate(`(async () => {
    const img = new Image();
    img.src = 'data:image/png;base64,${data}';
    await img.decode();
    const scale = img.width / innerWidth;
    const x0 = Math.max(0, Math.floor(${region.x} * scale));
    const y0 = Math.max(0, Math.floor(${region.y} * scale));
    const w = Math.max(1, Math.min(img.width - x0, Math.floor(${region.w} * scale)));
    const h = Math.max(1, Math.min(img.height - y0, Math.floor(${region.h} * scale)));
    const ctx = new OffscreenCanvas(w, h).getContext('2d', {willReadFrequently: true});
    ctx.drawImage(img, x0, y0, w, h, 0, 0, w, h);
    const px = ctx.getImageData(0, 0, w, h).data;
    let dark = 0;
    for (let i = 0; i < px.length; i += 4) {
      if (px[i] < 200 || px[i + 1] < 200 || px[i + 2] < 200) dark++;
    }
    return dark;
  })()`);
  return {count, png: Buffer.from(data, 'base64')};
};

const drawStroke = async (canvas) => {
  const sx = canvas.x + canvas.w * 0.36;
  const ex = canvas.x + canvas.w * 0.64;
  const cy = canvas.y + canvas.h * 0.48;
  await mouse({type: 'mouseMoved', x: sx, y: cy, pointerType: 'mouse'});
  await sleep(50);
  await mouse({type: 'mousePressed', x: sx, y: cy, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
  for (let i = 1; i <= 14; i++) {
    const t = i / 14;
    const x = sx + (ex - sx) * t;
    const y = cy + Math.sin(t * Math.PI) * 32;
    await mouse({type: 'mouseMoved', x, y, button: 'left', buttons: 1, pointerType: 'mouse'});
    await sleep(16);
  }
  await mouse({type: 'mouseReleased', x: ex, y: cy, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
  return {
    x: Math.round(sx - 60),
    y: Math.round(cy - 80),
    w: Math.round((ex - sx) + 120),
    h: 220,
  };
};

const probeScript = (theme) => `(() => {
  localStorage.clear();
  localStorage.setItem('layer.preferences.v1', JSON.stringify({theme: '${theme}'}));
  localStorage.setItem('capy-theme-hint', '${theme}');
  const state = {mapCalls: 0, readLabels: [], stallMap: false, stalledCount: 0, pending: [], rafCount: 0, presents: new Map()};
  const origPresent = GPUCanvasContext.prototype.getCurrentTexture;
  GPUCanvasContext.prototype.getCurrentTexture = function () {
    state.presents.set(this.canvas, (state.presents.get(this.canvas) || 0) + 1);
    return origPresent.call(this);
  };
  const origMap = GPUBuffer.prototype.mapAsync;
  GPUBuffer.prototype.mapAsync = function (...args) {
    const mode = args[0];
    const isRead = (mode & 1) !== 0;
    const isRasterCapture = isRead && (this.label || '').toLowerCase().includes('raster');
    if (isRead) state.readLabels.push((this.label || '(unlabeled)') + ':' + this.size);
    if (isRasterCapture) state.mapCalls++;
    if (state.stallMap && isRasterCapture) {
      state.stalledCount++;
      const self = this;
      return new Promise((resolve, reject) => {
        state.pending.push(() => origMap.apply(self, args).then(resolve, reject));
      });
    }
    return origMap.apply(this, args);
  };
  (function tick() {
    state.rafCount++;
    requestAnimationFrame(tick);
  })();
  window.__liveProbe = {
    resetMaps() { state.mapCalls = 0; state.readLabels.length = 0; },
    maps() { return state.mapCalls; },
    readLabels() { return state.readLabels.slice(); },
    setStall(v) { state.stallMap = !!v; if (!v) this.releaseStall(); },
    stalled() { return state.stalledCount; },
    releaseStall() {
      state.stallMap = false;
      const list = state.pending.splice(0, state.pending.length);
      for (const fn of list) fn();
    },
    raf() { return state.rafCount; },
    uiPresents() { return state.presents.get(document.querySelector('canvas.ctk-content')) || 0; },
  };
})();`;

const runJourney = async (theme, checkStalledReadback) => {
  workers.length = 0;
  const {identifier} = await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: probeScript(theme)});
  await cdp.call('Emulation.setEmulatedMedia', {features: [{name: 'prefers-color-scheme', value: theme}]});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/?theme=${theme}`});
  await loaded;
  await until(`!document.getElementById('launch') && !!document.querySelector('.ctk-a11y [role=button]')`, `${theme} launch`);
  await sleep(600);
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]')?.focus(); document.activeElement?.blur()`);
  await sleep(300);
  const alreadyCanvas = await nodeBox(`document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]')`);
  if (!alreadyCanvas) {
    const newBtn = await until(`(() => {
      const el = [...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(n => /^New(?: drawing)?$/.test(n.getAttribute('aria-label')) && n.getBoundingClientRect().width > 0);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {cx: r.left + r.width / 2, cy: r.top + r.height / 2};
    })()`, `${theme} gallery New button`);
    await sleep(600);
    await tap(newBtn.cx, newBtn.cy);
    const createBtn = await until(`(() => {
      const el = [...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(n => /^Create$/.test(n.getAttribute('aria-label')) && n.getBoundingClientRect().width > 0);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {cx: r.left + r.width / 2, cy: r.top + r.height / 2};
    })()`, `${theme} New drawing Create button`);
    await tap(createBtn.cx, createBtn.cy);
  }
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]')`, `${theme} a11y canvas`);
  await sleep(700);

  const brushTool = await nodeBox(`[...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(el => el.getAttribute('aria-label')?.includes('Paint Brush'))`);
  assert.ok(brushTool, `${theme}: Paint Brush tool button present`);
  await tap(brushTool.cx, brushTool.cy);
  await sleep(300);
  const paintChip = await until(`(() => {
    const el = [...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(n => n.getAttribute('aria-label') === 'Paint' && n.getBoundingClientRect().top > 60 && n.getBoundingClientRect().top < 140);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {cx: r.left + r.width / 2, cy: r.top + r.height / 2};
  })()`, `${theme} Paint set chip`, 10000);
  await tap(paintChip.cx, paintChip.cy);
  await sleep(250);
  const pb = await until(`(() => {
    const el = [...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(n => n.getAttribute('aria-label') === 'Paintbrush' && n.getBoundingClientRect().width > 0);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {cx: r.left + r.width / 2, cy: r.top + r.height / 2, selected: el.getAttribute('aria-description') === 'Selected'};
  })()`, `${theme} Paintbrush preset`, 10000);
  if (!pb.selected) {
    await tap(pb.cx, pb.cy);
    await sleep(300);
  }
  const brushDialog = await nodeBox(`document.querySelector('.ctk-a11y [aria-label="Search settings"]')`);
  if (brushDialog) {
    for (const type of ['keyDown', 'keyUp']) {
      await cdp.call('Input.dispatchKeyEvent', {type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27});
    }
    await sleep(300);
  }
  await sleep(1800);

  const canvas = await nodeBox(`document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]')`);
  assert.ok(canvas, `${theme}: Drawing canvas box present`);

  const strokeRegion = {
    x: Math.round(canvas.x + canvas.w * 0.36 - 60),
    y: Math.round(canvas.y + canvas.h * 0.48 - 80),
    w: Math.round(canvas.w * 0.28 + 120),
    h: 220,
  };
  const blankBefore = await captureInkCount(strokeRegion);

  await drawStroke(canvas);
  await until(`window.__liveProbe.maps() > 0`, `${theme} initial stroke raster capture`, 15000);
  await sleep(400);
  const drawn = await captureInkCount(strokeRegion);
  assert.ok(drawn.count > blankBefore.count + 200, `${theme}: stroke drew ink (${blankBefore.count} -> ${drawn.count})`);

  const editMenu = await nodeBox(`[...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(el => el.getAttribute('aria-label') === 'Edit' && el.getBoundingClientRect().top < 40)`);
  assert.ok(editMenu, `${theme}: Edit menu button visible`);
  await tap(editMenu.cx, editMenu.cy);
  const editLastMenuItem = await until(`(() => {
    const el = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(n => n.getAttribute('aria-label')?.startsWith('Update last stroke') && n.getBoundingClientRect().width > 0);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {cx: r.left + r.width / 2, cy: r.top + r.height / 2};
  })()`, `${theme} Edit -> Edit last stroke menu item`, 10000);
  await tap(editLastMenuItem.cx, editLastMenuItem.cy);
  await sleep(350);

  const slider = await nodeBox(`[...document.querySelectorAll('.ctk-a11y [role=slider][aria-label]')].find(el => el.getAttribute('aria-label') === 'Brush size' && el.getBoundingClientRect().width > 60 && el.getBoundingClientRect().left < 340)`);
  assert.ok(slider, `${theme}: Brush size slider visible in Tool panel`);

  await cdp.evaluate(`window.__liveProbe.resetMaps()`);
  const startX = slider.x + slider.w * 0.25;
  const endX = slider.x + slider.w * 0.88;
  await mouse({type: 'mouseMoved', x: startX, y: slider.cy, pointerType: 'mouse'});
  await sleep(60);
  await mouse({type: 'mousePressed', x: startX, y: slider.cy, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
  for (let i = 1; i <= 8; i++) {
    const x = startX + (endX - startX) * (i / 8);
    await mouse({type: 'mouseMoved', x, y: slider.cy, button: 'left', buttons: 1, pointerType: 'mouse'});
    await sleep(45);
  }
  await sleep(450);
  const previewMaps = await cdp.evaluate(`window.__liveProbe.maps()`);
  const readLabels = await cdp.evaluate(`window.__liveProbe.readLabels()`);
  const enlarged = await captureInkCount(strokeRegion);
  assert.equal(previewMaps, 0, `${theme}: preview drag must stay GPU-only with zero raster capture readbacks (got ${previewMaps}, reads=${JSON.stringify(readLabels)})`);
  assert.ok(workers.includes('capy-live-edit'), `${theme}: candidate generation ran off main thread in capy-live-edit worker (workers: ${workers.join(', ')})`);

  assert.ok(enlarged.count > drawn.count * 1.4, `${theme}: dragging Size enlarged the stroke live (${drawn.count} -> ${enlarged.count})`);
  if (captureDir) {
    await writeFile(join(captureDir, `edit-last-stroke-${theme}.png`), enlarged.png);
  }

  await mouse({type: 'mouseReleased', x: endX, y: slider.cy, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
  await until(`window.__liveProbe.maps() > 0`, `${theme} settle readback`, 15000);
  await sleep(500);
  assert.ok(workers.includes('capy-raster-encode'), `${theme}: capy-raster-encode encoded settled tiles`);

  const settled = await captureInkCount(strokeRegion);
  assert.ok(settled.count > drawn.count * 1.3, `${theme}: settled stroke stayed enlarged (${drawn.count} -> ${settled.count})`);

  await cdp.call('Input.dispatchKeyEvent', {type: 'keyDown', key: 'z', code: 'KeyZ', windowsVirtualKeyCode: 90, modifiers: 2});
  await cdp.call('Input.dispatchKeyEvent', {type: 'keyUp', key: 'z', code: 'KeyZ', windowsVirtualKeyCode: 90, modifiers: 2});
  await sleep(500);
  const undone = await captureInkCount(strokeRegion);
  assert.ok(undone.count < drawn.count * 0.25, `${theme}: Undo removed the amended stroke in one step (${settled.count} -> ${undone.count})`);

  if (checkStalledReadback) {
    await drawStroke(canvas);
    await sleep(700);
    await cdp.evaluate(`window.__liveProbe.setStall(true)`);
    await mouse({type: 'mouseMoved', x: endX, y: slider.cy, pointerType: 'mouse'});
    await sleep(50);
    await mouse({type: 'mousePressed', x: endX, y: slider.cy, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
    await mouse({type: 'mouseMoved', x: slider.x + slider.w * 0.55, y: slider.cy, button: 'left', buttons: 1, pointerType: 'mouse'});
    await sleep(120);
    await mouse({type: 'mouseReleased', x: slider.x + slider.w * 0.55, y: slider.cy, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
    await until(`window.__liveProbe.stalled() > 0`, 'stalled readback entered mapAsync', 15000);

    const rafBefore = await cdp.evaluate(`window.__liveProbe.raf()`);
    const uiBefore = await cdp.evaluate(`window.__liveProbe.uiPresents()`);
    await tap(73, 23);
    await sleep(300);
    const menuOpen = await cdp.evaluate(`getComputedStyle(document.querySelector('canvas.ctk-menu')).display !== 'none'`);
    for (const type of ['keyDown', 'keyUp']) {
      await cdp.call('Input.dispatchKeyEvent', {type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27});
    }
    await sleep(350);
    const rafAfter = await cdp.evaluate(`window.__liveProbe.raf()`);
    const uiAfter = await cdp.evaluate(`window.__liveProbe.uiPresents()`);
    assert.ok(rafAfter - rafBefore >= 10, `page stayed responsive with stalled readback (raf delta ${rafAfter - rafBefore})`);
    assert.ok(menuOpen && uiAfter > uiBefore, `UI opened and presented File menu while readback hung (menuOpen=${menuOpen}, ui=${uiBefore}->${uiAfter})`);

    await cdp.evaluate(`window.__liveProbe.releaseStall()`);
    await sleep(500);
  }

  await cdp.call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
  console.log(`Edit last stroke web journey (${theme}): stroke ${drawn.count}px -> preview ${enlarged.count}px -> settled ${settled.count}px -> undo ${undone.count}px; workers=${[...new Set(workers)].join(',')}`);
};

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Target.setAutoAttach', {autoAttach: true, waitForDebuggerOnStart: false, flatten: true});
  await runJourney('light', true);
  await runJourney('dark', false);
  assert.deepEqual(cdp.errors, []);
} finally {
  await cdp.close();
  server.close();
}
