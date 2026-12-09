import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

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
const control = pattern => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => {
    const box = element.getBoundingClientRect();
    return ${pattern}.test(element.getAttribute('aria-label')) && element.getAttribute('role') === 'button' && box.width > 0 && box.y < 65;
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
const canvasShown = `[...document.querySelectorAll('.ctk-a11y [aria-label]')].some(element => element.getAttribute('aria-label') === 'Drawing canvas')`;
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
    frames.push({canvas: ${canvasShown}, gallery: !!${control(/^New(?:…|$)/)}, splash: document.documentElement.dataset.launchView ?? 'canvas'});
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
  const newDrawing = await until(control(/^New(?:…|$)/), 'the gallery offers New');
  await new Promise(resolve => setTimeout(resolve, 2000));
  await cdp.settle();
  await press(newDrawing);
  await until(canvasShown, 'New opens a canvas');
  await until(`${lastView} === 'canvas'`, 'the canvas is saved as the last view');
  await press(await until(control(/^Gallery(?:$|[ …(])/), 'the canvas offers Gallery'));
  await until(`${lastView} === 'gallery'`, 'leaving for the gallery saves it as the last view');

  const reloaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.reload', {ignoreCache: false});
  await reloaded;
  await until(`!document.getElementById('launch') && window.__launchFrames.some(frame => frame.gallery)`, 'the reload shows the gallery');
  await new Promise(resolve => setTimeout(resolve, 3000));
  const recorded = await cdp.evaluate('window.__launchFrames');
  const canvasFrames = recorded.filter(frame => frame.canvas).length;
  assert.equal(canvasFrames, 0, `reloading from the gallery showed the canvas in ${canvasFrames} of ${recorded.length} frames`);
  assert.ok(recorded.every(frame => frame.splash === 'gallery'), 'the splash takes the gallery colours from its first frame');
  assert.deepEqual(cdp.errors, []);
  console.log(`Launch view smoke: none of ${recorded.length} frames after reloading from the gallery showed the canvas`);
} finally {
  await cdp.close();
  server.close();
}
