import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {installSessionStoreFixture} from './session-store-fixture.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'leave-smoke');
if (!process.argv.some(arg => arg.startsWith('--site='))) execFileSync('bash', ['apps/layer-web-gpu/build.sh', site, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  if (request.url === '/blank.html') return response.writeHead(200, {'content-type': 'text/html'}).end('<!doctype html><title>Blank</title>');
  try {
    const path = join(site, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const notices = [];
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method !== 'Runtime.consoleAPICalled') return;
  const text = event.params.args.map(arg => arg.value || arg.description).join(' ');
  if (event.params.type === 'error') cdp.report(text);
  if (text.startsWith('Capy Canvas recovery storage:')) notices.push(text);
}});
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.fail(`${step}: ${expression} never held`);
};
const launched = `!document.getElementById('launch') && !!document.querySelector('canvas.ctk-content')`;
const navigate = async path => {
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}${path}`});
  await loaded;
};
const guarded = `(() => { const event = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(event); return event.defaultPrevented; })()`;
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const control = pattern => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => ${pattern}.test(element.getAttribute('aria-label')));
  if (!found) return null;
  const {x, y, width, height} = found.getBoundingClientRect();
  return width > 0 && [x + width / 2, y + height / 2];
})()`;
const press = async (pattern, step) => {
  const [x, y] = await until(control(pattern), step);
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  await new Promise(resolve => setTimeout(resolve, 60));
  await mouse({type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1});
};
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Page.bringToFront');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `window.persistRequests = 0;
    const persist = StorageManager.prototype.persist;
    StorageManager.prototype.persist = function () { window.persistRequests++; return persist.call(this); };`});
  await navigate('/');
  await until(launched, 'launch');
  await until('window.persistRequests > 0', 'the recovery store asks the browser to keep its storage');
  await until(`!!document.querySelector('.ctk-a11y [role=button]')`, 'the UI publishes its controls');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await until(control(/^New(?: drawing)?$/), 'the gallery offers New');
  await new Promise(resolve => setTimeout(resolve, 2000));
  await cdp.settle();
  await press(/^New(?: drawing)?$/, 'the gallery still offers New');
  await press(/^Create$/, 'New opens the New drawing dialog');
  await until(control(/^Drawing canvas$/), 'New opens a canvas');
  await new Promise(resolve => setTimeout(resolve, 3000));
  assert.equal(await cdp.evaluate(guarded), false, 'an untouched drawing leaves the page without a warning');
  const [x, y] = [700, 450];
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  for (let step = 1; step <= 20; step++) {
    await mouse({type: 'mouseMoved', x: x + step * 8, y: y + step * 4, button: 'left', buttons: 1});
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  await mouse({type: 'mouseReleased', x: x + 160, y: y + 80, button: 'left', buttons: 0, clickCount: 1});
  await until(guarded, 'a stroke not yet in the recovery copy makes leaving warn', 10000);
  await until(`!${guarded}`, 'the warning ends once the stroke is checkpointed');
  assert.equal(await cdp.evaluate('window.persistRequests'), 1, 'storage is requested once per page');
  assert.equal(notices.length, 1, 'the storage outcome is logged once');
  await installSessionStoreFixture(cdp.evaluate);
  const key = await cdp.evaluate(`sessionStoreFixture.windows().then(windows => windows.flatMap(({manifest}) => manifest?.drawings ?? []).map(drawing => drawing.key)[0])`);
  assert.ok(key, 'the checkpointed drawing is listed');
  await navigate('/blank.html');
  await until(`(async () => {
    const root = await (await (await navigator.storage.getDirectory()).getDirectoryHandle('capy-session-store')).getDirectoryHandle('drawings');
    const drawing = await root.getDirectoryHandle(${JSON.stringify(key)});
    for (const name of ['head.0', 'head.1', 'head.json']) await drawing.removeEntry(name).catch(error => { if (error.name !== 'NotFoundError') throw error; });
    return true;
  })().catch(() => false)`, 'the drawing loses its published checkpoint');
  await navigate('/');
  await until(launched, 'relaunch');
  await installSessionStoreFixture(cdp.evaluate);
  await until(`sessionStoreFixture.windows().then(windows => windows.length > 0 && windows.every(({manifest}) => !manifest?.drawings.some(drawing => drawing.key === ${JSON.stringify(key)})))`,
    'a listed drawing with no saved checkpoint leaves the session without being offered', 30000);
  assert.deepEqual(cdp.errors, []);
  console.log(`Leave smoke: storage requested once (${notices[0]}), leaving warns only while a stroke is not yet in the recovery copy, and a listed drawing with no saved checkpoint reopens without being offered`);
} finally {
  await cdp.close();
  server.close();
}
