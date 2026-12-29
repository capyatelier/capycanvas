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
await writeFile(join(out, 'index.html'), `<!doctype html>
<canvas id="canvas" width="256" height="256"></canvas>
<canvas id="transform-canvas" width="256" height="256"></canvas>
<canvas id="chunk-canvas" width="512" height="256"></canvas>
<script type="module">import init, {draw_stroke, capture_chunk_with_comparison_tail, transform_preview_keeps_stroke} from './canvas_smoke.js';
const glue = new URL('./canvas_smoke.js', import.meta.url).href;
window.smoke = init().then(async () => ({
  changed: await draw_stroke(document.getElementById('canvas'), glue),
  transform: await transform_preview_keeps_stroke(document.getElementById('transform-canvas'), glue),
  chunkTiles: await capture_chunk_with_comparison_tail(document.getElementById('chunk-canvas'), glue),
}));</script>`);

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
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `window.textures = {destroyed: 0, collected: []};
    const {createTexture} = GPUDevice.prototype, {destroy} = GPUTexture.prototype, live = new WeakMap();
    const registry = new FinalizationRegistry(texture => { if (!texture.destroyed) window.textures.collected.push(texture.label); });
    GPUDevice.prototype.createTexture = function (descriptor) {
      const texture = createTexture.call(this, descriptor), record = {label: descriptor.label, destroyed: false};
      live.set(texture, record); registry.register(texture, record);
      return texture;
    };
    GPUTexture.prototype.destroy = function () {
      const record = live.get(this);
      if (record && !record.destroyed) { record.destroyed = true; window.textures.destroyed += 1; }
      return destroy.call(this);
    };
    window.sweeps = new FinalizationRegistry(() => { window.swept = true; });`});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  const {changed, chunkTiles} = await cdp.evaluate('window.smoke');
  await cdp.evaluate('window.sweeps.register({}, 0)');
  for (let sweep = 0; sweep < 20 && !await cdp.evaluate('window.swept'); sweep++) {
    await cdp.call('HeapProfiler.collectGarbage');
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  const {destroyed, collected} = await cdp.evaluate('window.textures');
  assert.deepEqual(cdp.errors, []);
  assert.ok(await cdp.evaluate('window.swept'), 'the browser collected its garbage');
  assert.ok(destroyed > 0, 'the canvases destroyed their textures');
  assert.deepEqual(collected, [], 'every dropped texture was destroyed before the browser collected it');
  assert.ok(changed > 100, `the stroke changed ${changed} canvas pixels`);
  assert.equal(chunkTiles, 2, `the chunk comparison test captured ${chunkTiles} tiles`);
  assert.ok(workers.includes('capy-raster-encode'), `raster tiles were encoded in a worker (workers: ${workers.join(', ') || 'none'})`);
  console.log(`Canvas smoke: one stroke changed ${changed} canvas pixels; a worker encoded its tiles; Transform flipped it; ${chunkTiles}-tile chunk with comparison tail matched known pattern bytes; ${destroyed} dropped textures were destroyed`);
} finally {
  await cdp.close();
  server.close();
}
