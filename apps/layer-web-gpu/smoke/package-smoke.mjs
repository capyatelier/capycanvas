import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {packageWeb, writeWorker} from '../package.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const released = process.argv.includes('--prebuilt') ? join(root, 'dist/capycanvas') : packageWeb();
assert.ok(existsSync(join(released, '.capy-package')), 'Build the package first');
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const fixture = mkdtempSync(join(target, 'package-smoke-'));
const update = join(fixture, 'update');
cpSync(released, update, {recursive: true});
let html = readFileSync(join(update, 'index.html'), 'utf8');
const entry = html.match(/assets\/start\.[0-9a-f]{20}\.js/)[0];
const changed = readFileSync(join(update, entry), 'utf8') + '\nglobalThis.capyTestRelease = "updated";';
const renamed = entry.replace(/\.[0-9a-f]{20}\./, `.${createHash('sha256').update(changed).digest('hex').slice(0, 20)}.`);
writeFileSync(join(update, renamed), changed);
rmSync(join(update, entry));
writeFileSync(join(update, 'index.html'), html.replaceAll(entry, renamed));
writeWorker(update);

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json',
  '.webmanifest': 'application/manifest+json', '.png': 'image/png', '.md': 'text/plain'};
const state = {online: true, site: released};
const server = createServer((request, response) => {
  if (!state.online) return request.socket.destroy();
  const path = join(state.site, decodeURIComponent(new URL(request.url, 'http://localhost').pathname).replace(/^\/$/, '/index.html'));
  try {
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream', 'cache-control': 'no-cache'}).end(readFileSync(path));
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
const started = async step => {
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.reload', {ignoreCache: false});
  await loaded;
  await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
    if (!document.getElementById('launch') && document.querySelector('canvas.ctk-content')) resolve();
    else if (performance.now() - start > 90000) reject(Error(${JSON.stringify(step)} + ': the app never started: ' + document.getElementById('launch-notice')?.textContent));
    else setTimeout(poll, 50); })(); })`);
  return cdp.evaluate(`(async () => ({controlled: !!navigator.serviceWorker.controller, release: globalThis.capyTestRelease ?? 'released',
    caches: (await caches.keys()).filter(key => key.startsWith('capycanvas:')).length}))()`);
};
const until = async (expression, step) => {
  for (let waited = 0; waited < 60000; waited += 250) {
    if (await cdp.evaluate(expression)) return;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.fail(`${step}: ${expression} never held`);
};
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until('navigator.serviceWorker.ready.then(() => true)', 'install');
  let now = await started('first controlled launch');
  assert.deepEqual(now, {controlled: true, release: 'released', caches: 1}, 'the package worker controls the app and precaches it');
  state.online = false;
  now = await started('offline launch');
  assert.equal(now.release, 'released', 'the precached release starts offline');
  state.online = true;
  state.site = update;
  now = await started('update launch');
  assert.equal(now.release, 'updated', 'a new release at the same ./sw.js reaches open installs on the next launch');
  const version = readFileSync(join(update, '.capy-package'), 'utf8').trim();
  await until(`(async () => (await caches.keys()).some(key => key.endsWith(':${version}'))
    && (({installing, waiting}) => !installing && !waiting)(await navigator.serviceWorker.getRegistration()))()`, 'update activation');
  state.online = false;
  now = await started('offline launch after the update');
  assert.equal(now.release, 'updated', 'the updated release is what starts offline');
  assert.deepEqual(cdp.errors, []);
  console.log('Package smoke: the packaged app starts, runs offline from its worker and updates in place through ./sw.js');
} finally {
  await cdp.close();
  server.close();
  rmSync(fixture, {recursive: true, force: true});
}
