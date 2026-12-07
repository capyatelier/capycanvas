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
const out = join(target, 'ctk-web-teardown');
execFileSync('cargo', ['build', '--locked', '--target', 'wasm32-unknown-unknown', '-p', 'ctk-web', '--example', 'teardown'], {cwd: root, stdio: 'inherit'});
execFileSync(process.env.LAYER_WASM_BINDGEN || 'wasm-bindgen', ['--target', 'web', '--out-dir', out,
  join(target, 'wasm32-unknown-unknown/debug/examples/teardown.wasm')], {stdio: 'inherit'});
await writeFile(join(out, 'index.html'), `<!doctype html><div id="app" style="width:400px;height:300px"></div>
<script type="module">import init, {close_after_launch} from './teardown.js';
window.teardown = init().then(() => close_after_launch());</script>`);

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
  if (event.method === 'Runtime.exceptionThrown') cdp.report(event.params.exceptionDetails.exception?.description || event.params.exceptionDetails.text);
}});
const safariResizeObserver = `delete ResizeObserverEntry.prototype.devicePixelContentBoxSize;
const observe = ResizeObserver.prototype.observe;
ResizeObserver.prototype.observe = function (target, options) {
  if (options?.box === 'device-pixel-content-box') throw new TypeError('Type error');
  return observe.call(this, target, options);
};`;
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  for (const [browser, script] of [['Chromium', ''], ['Safari', safariResizeObserver]]) {
    const {identifier} = await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: script});
    const loaded = cdp.once('Page.loadEventFired', 60000);
    await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
    await loaded;
    const [launched, remaining] = await cdp.evaluate('window.teardown.then(counts => [...counts])');
    assert.ok(launched > 0, `${browser}: the shell attached its canvases`);
    assert.equal(remaining, 0, `${browser}: the shell detached its canvases before teardown finished`);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased'])
      await cdp.call('Input.dispatchMouseEvent', {type, x: 50, y: 50, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1});
    await new Promise(resolve => setTimeout(resolve, 300));
    assert.deepEqual(cdp.errors, [], browser);
    await cdp.call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
    console.log(`Teardown smoke (${browser}): ${launched} canvases attached, none left once the shell exit completed`);
  }
} finally {
  await cdp.close();
  server.close();
}
