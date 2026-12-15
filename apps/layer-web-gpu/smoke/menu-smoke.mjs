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
const out = join(target, 'menu-smoke');
execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const tap = async (x, y) => {
  await mouse({type: 'mouseMoved', x, y});
  await sleep(100);
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  await sleep(80);
  await mouse({type: 'mouseReleased', x, y, button: 'left', clickCount: 1});
};
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(100);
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
const escape = async () => {
  for (const type of ['keyDown', 'keyUp']) await cdp.call('Input.dispatchKeyEvent', {type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27});
};
const state = () => cdp.evaluate(`({menu: getComputedStyle(document.querySelector('canvas.ctk-menu')).display !== 'none',
  presents: window.presents.get(document.querySelector('canvas.ctk-content')) || 0})`);
const step = async (action, menu, name) => {
  const before = await state();
  await action();
  for (let waited = 0; waited < 3000; waited += 50) {
    const now = await state();
    if (now.menu === menu && now.presents > before.presents) return;
    await sleep(50);
  }
  assert.fail(`${name}: the File menu is ${(await state()).menu ? 'open' : 'closed'} and the UI presented nothing new`);
};
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `window.presents = new Map();
    const current = GPUCanvasContext.prototype.getCurrentTexture;
    GPUCanvasContext.prototype.getCurrentTexture = function () { window.presents.set(this.canvas, (window.presents.get(this.canvas) || 0) + 1); return current.call(this); };`});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
    if (document.querySelector('canvas.ctk-content') && window.presents.get(document.querySelector('canvas.ctk-content')) > 0) resolve();
    else if (performance.now() - start > 90000) reject(Error('the UI never presented')); else setTimeout(poll, 50); })(); })`);
  await sleep(3000);
  assert.equal(await cdp.evaluate("document.getElementById('launch')"), null, 'the splash is gone once the app has started');
  await until(`!!document.querySelector('.ctk-a11y [role=button]')`, 'the UI publishes its controls');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await tap(...await until(control(/^New(?: drawing)?$/), 'the gallery offers New'));
  await tap(...await until(control(/^Create$/, false), 'New opens the New drawing dialog'));
  await until(`[...document.querySelectorAll('.ctk-a11y [aria-label]')].some(element => element.getAttribute('aria-label') === 'Drawing canvas')`, 'New opens a canvas');
  await sleep(1000);
  const file = () => tap(73, 23);
  await step(file, true, 'press on File');
  await step(escape, false, 'Escape');
  await step(file, true, 'press on File again');
  await step(file, false, 'press on the open menu\'s owner');
  await step(file, true, 'press on File a third time');
  await step(() => tap(1000, 700), false, 'press outside the menu');
  assert.deepEqual(cdp.errors, []);
  console.log('Menu smoke: File opens on press and closes on Escape, on its owner and outside, presenting each change');
} finally {
  await cdp.close();
  server.close();
}
