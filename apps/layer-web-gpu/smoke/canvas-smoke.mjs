import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const out = join(target, 'canvas-smoke');
execFileSync('cargo', ['build', '--locked', '--profile', 'dev-perf', '--target', 'wasm32-unknown-unknown',
  '-p', 'layer-web-gpu', '--example', 'canvas_smoke'], {cwd: root, stdio: 'inherit'});
execFileSync(process.env.LAYER_WASM_BINDGEN || 'wasm-bindgen', ['--target', 'web', '--out-dir', out,
  join(target, 'wasm32-unknown-unknown/dev-perf/examples/canvas_smoke.wasm')], {stdio: 'inherit'});
await writeFile(join(out, 'index.html'), `<!doctype html><canvas id="canvas" width="256" height="256"></canvas>
<script type="module">import init, {draw_stroke} from './canvas_smoke.js';
window.smoke = init().then(() => draw_stroke(document.getElementById('canvas'), new URL('./canvas_smoke.js', import.meta.url).href));</script>`);

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const workers = [];
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
  if (event.method === 'Target.attachedToTarget' && event.params.targetInfo.type === 'worker') workers.push(event.params.targetInfo.title);
}});
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Target.setAutoAttach', {autoAttach: true, waitForDebuggerOnStart: false, flatten: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  const changed = await cdp.evaluate('window.smoke');
  assert.deepEqual(cdp.errors, []);
  assert.ok(changed > 100, `the stroke changed ${changed} canvas pixels`);
  assert.ok(workers.includes('capy-raster-encode'), `raster tiles were encoded in a worker (workers: ${workers.join(', ') || 'none'})`);
  console.log(`Canvas smoke: one stroke changed ${changed} canvas pixels; a worker encoded its tiles; Transform flipped it`);
} finally {
  await cdp.close();
  server.close();
}
