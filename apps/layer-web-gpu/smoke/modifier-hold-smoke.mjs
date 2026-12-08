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
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(target, 'modifier-hold-smoke');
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
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900', '--force-device-scale-factor=1',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const keyboards = {
  other: {modifiers: {Alt: 1}, space: ' '},
  apple: {modifiers: {Alt: 1}, space: ' ', userAgent: {
    userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36',
    platform: 'MacIntel', userAgentMetadata: {platform: 'macOS', platformVersion: '15.0.0', architecture: 'arm', model: '', mobile: false}}},
};
const key = (type, keyName, code, modifiers, virtualKey) => cdp.call('Input.dispatchKeyEvent', {
  type, key: keyName, code, modifiers, windowsVirtualKeyCode: virtualKey, ...(type === 'keyDown' && keyName.length === 1 ? {text: keyName} : {}),
});
const cursor = () => cdp.evaluate("getComputedStyle(document.getElementById('capy')).cursor");
const sampling = () => cdp.evaluate(`[...document.querySelectorAll('.ctk-a11y [aria-description=Selected]')].some(node => node.getAttribute('aria-label').startsWith('Eyedropper'))`);
const settled = async (read, expected, what) => {
  let value;
  for (let waited = 0; waited < 3000; waited += 50) {
    if ((value = await read()) === expected) return;
    await sleep(50);
  }
  assert.fail(`${what}: expected ${expected}, read ${value}`);
};
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  for (const [name, keyboard] of Object.entries(keyboards)) {
    if (keyboard.userAgent) await cdp.call('Emulation.setUserAgentOverride', keyboard.userAgent);
    const loaded = cdp.once('Page.loadEventFired', 60000);
    await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/?${name}`});
    await loaded;
    await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
      if (document.querySelector('.ctk-a11y [role=button]')) resolve();
      else if (performance.now() - start > 90000) reject(Error('the UI never mounted its accessibility tree')); else setTimeout(poll, 50); })(); })`);
    await sleep(2000);
    await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
    await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: 700, y: 500});
    await settled(cursor, 'none', `${name}: the canvas draws its own cursor`);
    await settled(sampling, false, `${name}: the brush is active`);
    await key('rawKeyDown', 'Alt', 'AltLeft', keyboard.modifiers.Alt, 18);
    await settled(sampling, true, `${name}: holding Alt samples colour`);
    await key('keyDown', keyboard.space, 'Space', keyboard.modifiers.Alt, 32);
    await settled(cursor, 'zoom-out', `${name}: Alt+Space zooms out`);
    await key('keyUp', keyboard.space, 'Space', keyboard.modifiers.Alt, 32);
    await settled(cursor, 'none', `${name}: releasing Space ends the zoom`);
    await key('keyUp', 'Alt', 'AltLeft', 0, 18);
    await settled(sampling, false, `${name}: releasing Alt returns to the brush`);
  }
  assert.deepEqual(cdp.errors, []);
  console.log('Modifier hold smoke: on other and Apple keyboards, holding Alt samples colour and Alt+Space zooms out until released');
} finally {
  await cdp.close();
  server.close();
}
