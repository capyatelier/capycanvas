import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {openDrawing} from './page.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(target, 'pen-cursor-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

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
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const cursorAfterHover = async (pointerType, x, y) => {
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x, y, pointerType, force: 0});
  await sleep(250);
  return cdp.evaluate("getComputedStyle(document.getElementById('capy')).cursor");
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
    if (document.getElementById('launch') === null) resolve();
    else if (performance.now() - start > 90000) reject(Error('the app never started')); else setTimeout(poll, 50); })(); })`);
  await sleep(3000);
  await openDrawing(cdp);
  const header = [73, 23], canvas = [700, 500];
  assert.equal(await cursorAfterHover('mouse', ...header), 'default', 'the mouse shows an arrow over the header');
  for (const pointerType of ['mouse', 'pen']) {
    assert.equal(await cursorAfterHover(pointerType, ...canvas), 'none', `${pointerType}: the canvas draws its own cursor`);
    assert.equal(await cursorAfterHover(pointerType, ...header), 'default', `${pointerType}: the header shows an arrow`);
  }
  assert.deepEqual(cdp.errors, []);
  console.log('Pen cursor smoke: a pen on a desktop browser shows the arrow over the header and the canvas cursor over the canvas, as the mouse does');
} finally {
  await cdp.close();
  server.close();
}
