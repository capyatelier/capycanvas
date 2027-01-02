import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {gallerySettled, guarded} from './page.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'launch-view-smoke');
if (!process.argv.some(arg => arg.startsWith('--site='))) execFileSync('bash', ['apps/layer-web-gpu/build.sh', site, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  try {
    const path = join(site, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.fail(`${step}: ${expression} never held`);
};
const control = (pattern, barOnly = true) => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => {
    const box = element.getBoundingClientRect();
    return ${pattern}.test(element.getAttribute('aria-label')) && element.getAttribute('role') === 'button' && box.width > 0 && (${!barOnly} || box.y < 65);
  });
  if (!found) return null;
  const box = found.getBoundingClientRect();
  return [box.x + box.width / 2, box.y + box.height / 2];
})()`;
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const press = async ([x, y]) => {
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  await new Promise(resolve => setTimeout(resolve, 60));
  await mouse({type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1});
};
const paint = async ([x, y]) => {
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  for (let step = 1; step <= 20; step++) {
    await mouse({type: 'mouseMoved', x: x + step * 10, y: y + step * 4, button: 'left', buttons: 1});
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  await mouse({type: 'mouseReleased', x: x + 200, y: y + 80, button: 'left', buttons: 0, clickCount: 1});
};
const labels = `[...document.querySelectorAll('.ctk-a11y [aria-label]')].map(element => element.getAttribute('aria-label'))`;
const canvasShown = `${labels}.includes('Drawing canvas')`;
const launchRevealed = `!document.getElementById('launch') && Boolean(document.querySelector('.ctk-a11y [aria-label="Drawing workspace"]:not([aria-busy="true"])'))`;
const canvasPaintReady = `Boolean(document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]:not([aria-busy="true"])'))`;
const drawingName = `document.title.split(/ [—–-] /)[0].replace(/^[*•] ?/, '')`;
const lastView = `(() => { const saved = localStorage.getItem('layer.preferences.v1'); return saved === null ? null : JSON.parse(saved).last_view?.screen ?? 'gallery'; })()`;
const sampler = `(() => {
  const frames = window.__launchFrames = [];
  let reading = false;
  const tick = () => {
    const root = document.querySelector('.ctk-a11y [role=button]');
    if (!reading && root) {
      root.focus();
      document.activeElement.blur();
      reading = true;
    }
    const name = sessionStorage.getItem('launch-view-drawing');
    frames.push({canvas: ${canvasShown}, gallery: !!${control(/^New(?: drawing)?$/)}, splash: document.documentElement.dataset.launchView ?? 'canvas',
      named: !!name && ${labels}.some(label => label.replace(/^[*•] ?/, '').split(/ [—–-] |, /)[0] === name)});
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
})()`;
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: sampler});
  await cdp.call('Page.bringToFront');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  const newDrawing = await until(control(/^New(?: drawing)?$/), 'the gallery offers New');
  await until(gallerySettled, 'the gallery reveal settles');
  await cdp.settle();
  await press(newDrawing);
  await press(await until(control(/^Create$/, false), 'New opens the New drawing dialog'));
  await until(canvasShown, 'New opens a canvas');
  await until(`${lastView} === 'canvas'`, 'the canvas is saved as the last view');
  const name = await until(drawingName, 'the new drawing has a name');
  await until(`${labels}.some(label => label.includes(${JSON.stringify(name)}))`, `the canvas names ${name}`);
  await until(canvasPaintReady, 'the new canvas is paint-ready');
  await paint([700, 300]);
  await until(`/^[*•]/.test(document.title)`, 'the stroke marks the drawing as changed');
  await press(await until(control(/^Gallery(?:$|[ …(])/), 'the canvas offers Gallery'));
  await until(`${lastView} === 'gallery'`, 'leaving for the gallery saves it as the last view');
  const tile = `(() => {
    const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => element.getAttribute('aria-label').includes(${JSON.stringify(name)}) && element.getBoundingClientRect().width > 0 && element.getBoundingClientRect().y > 65);
    if (!found) return null;
    const box = found.getBoundingClientRect();
    return [box.x + box.width / 2, box.y + box.height / 2];
  })()`;
  await until(tile, `the gallery keeps ${name}`);
  await until(`!${guarded}`, `${name} is in the recovery copy before the first reload`);

  const reloaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.reload', {ignoreCache: false});
  await reloaded;
  await until(`${launchRevealed} && window.__launchFrames.some(frame => frame.gallery)`, 'the reload shows the gallery');
  const immediateTile = await until(tile, `the gallery shows ${name} immediately after reveal`);
  const recorded = await cdp.evaluate('window.__launchFrames');
  const canvasFrames = recorded.filter(frame => frame.canvas).length;
  assert.equal(canvasFrames, 0, `reloading from the gallery showed the canvas in ${canvasFrames} of ${recorded.length} frames`);
  assert.ok(recorded.every(frame => frame.splash === 'gallery'), 'the splash takes the gallery colours from its first frame');

  await cdp.evaluate(`sessionStorage.setItem('launch-view-drawing', ${JSON.stringify(name)})`);
  await press(immediateTile);
  await until(`${canvasShown} && ${lastView} === 'canvas'`, `${name} opens on the canvas from an immediate tap`);
  await until(canvasPaintReady, `${name} is paint-ready after opening`);
  await paint([700, 450]);
  await until(`/^[*•]/.test(document.title)`, `${name} records the stroke`);
  for (const type of ['rawKeyDown', 'keyUp']) await cdp.call('Input.dispatchKeyEvent', {type, modifiers: 2, key: 's', code: 'KeyS', windowsVirtualKeyCode: 83});
  await until(`!/^[*•]/.test(document.title)`, `Ctrl+S saves ${name}`);
  await press(await until(control(/^Gallery(?:$|[ …(])/), 'the canvas still offers Gallery'));
  await press(await until(tile, `the gallery still keeps ${name}`));
  await until(`${canvasShown} && ${lastView} === 'canvas'`, `${name} opens again`);
  await until(canvasPaintReady, `${name} is paint-ready again`);
  assert.doesNotMatch(await cdp.evaluate('document.title'), /^[*•]/, `${name} opens as saved`);

  const restored = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.reload', {ignoreCache: false});
  await restored;
  await until(`${launchRevealed} && window.__launchFrames.some(frame => frame.canvas && frame.named)`, `the reload shows ${name}`);
  await paint([700, 380]);
  await until(`/^[*•]/.test(document.title)`, `a held first stroke immediately after the reveal marks ${name} as changed`);
  await until(canvasPaintReady, `${name} completes paint readiness after the held first stroke`);
  const drawingFrames = await cdp.evaluate('window.__launchFrames');
  const named = drawingFrames.findIndex(frame => frame.canvas && frame.named);
  const after = drawingFrames.slice(named);
  const other = after.filter(frame => !frame.canvas || !frame.named).length;
  assert.equal(other, 0, `after reloading, ${name} gave way to another view in ${other} of ${after.length} frames`);
  assert.ok(drawingFrames.every(frame => frame.splash === 'canvas'), 'the splash keeps the canvas colours for a canvas launch');
  assert.deepEqual(cdp.errors, []);
  console.log(`Launch view smoke: none of ${recorded.length} frames after reloading from the gallery showed the canvas; immediate tap opened ${name}; reloading from ${name} reopened it, kept it for all ${after.length} frames, and replayed a held first stroke immediately after reveal`);
} finally {
  await cdp.close();
  server.close();
}
