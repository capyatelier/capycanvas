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
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'leave-smoke');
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
    if (await cdp.evaluate(expression)) return;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.fail(`${step}: ${expression} never held`);
};
const guarded = `(() => { const event = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(event); return event.defaultPrevented; })()`;
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `window.persistRequests = 0;
    const persist = StorageManager.prototype.persist;
    StorageManager.prototype.persist = function () { window.persistRequests++; return persist.call(this); };`});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until(`!document.getElementById('launch') && !!document.querySelector('canvas.ctk-ui')`, 'launch');
  await until('window.persistRequests === 1', 'the recovery store asks the browser to keep its storage');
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
  assert.deepEqual(cdp.errors, []);
  console.log(`Leave smoke: storage requested once (${notices[0]}), and leaving warns only while a stroke is not yet in the recovery copy`);
} finally {
  await cdp.close();
  server.close();
}
