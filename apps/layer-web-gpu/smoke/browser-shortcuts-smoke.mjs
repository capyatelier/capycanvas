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
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'browser-shortcuts-smoke');
if (!process.argv.some(arg => arg.startsWith('--site='))) execFileSync('bash', ['apps/layer-web-gpu/build.sh', site, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(site, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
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

const press = async (keyName, code, virtualKey, modifiers = 0) => {
  const type = keyName.length === 1 && modifiers === 0 ? 'keyDown' : 'rawKeyDown';
  await cdp.call('Input.dispatchKeyEvent', {
    type, key: keyName, code, modifiers, windowsVirtualKeyCode: virtualKey,
    ...(type === 'keyDown' ? {text: keyName} : {}),
  });
  await cdp.call('Input.dispatchKeyEvent', {type: 'keyUp', key: keyName, code, modifiers, windowsVirtualKeyCode: virtualKey});
};
const selectedTool = needle => cdp.evaluate(`[...document.querySelectorAll('.ctk-a11y [aria-description=Selected]')].some(node => node.getAttribute('aria-label')?.includes(${JSON.stringify(needle)}))`);
const settled = async (read, expected, what) => {
  let value;
  for (let waited = 0; waited < 5000; waited += 50) {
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
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
    if (!document.getElementById('launch') && document.querySelector('.ctk-a11y [role=button]')) resolve();
    else if (performance.now() - start > 90000) reject(Error('the UI never mounted')); else setTimeout(poll, 50); })(); })`);
  await sleep(1000);
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur();
    window.__keys = [];
    window.addEventListener('keydown', event => {
      window.__keys.push({key: event.key, code: event.code, ctrl: event.ctrlKey, prevented: event.defaultPrevented});
      if (!event.defaultPrevented && (event.key === 'F5' || (event.ctrlKey && ['r', 't', 'w', 'l'].includes(event.key.toLowerCase())))) {
        event.preventDefault();
      }
    });`);

  await press('e', 'KeyE', 69);
  await settled(() => selectedTool('Eraser'), true, 'E selects Eraser');
  await press('b', 'KeyB', 66);
  await settled(() => selectedTool('Brush'), true, 'B selects Brush');
  await press('z', 'KeyZ', 90, 2);
  await press('k', 'KeyK', 75, 2);
  await settled(() => cdp.evaluate(`!!document.querySelector('.ctk-a11y [aria-label="Search commands"]')`), true, 'Ctrl+K opens Command Search');
  await press('Escape', 'Escape', 27);
  await settled(() => cdp.evaluate(`!document.querySelector('.ctk-a11y [aria-label="Search commands"]')`), true, 'Escape closes Command Search');
  await cdp.call('Input.dispatchKeyEvent', {type: 'keyDown', key: ' ', code: 'Space', windowsVirtualKeyCode: 32, text: ' '});
  await settled(() => cdp.evaluate(`getComputedStyle(document.getElementById('capy')).cursor`), 'grab', 'Space pans');
  await cdp.call('Input.dispatchKeyEvent', {type: 'keyUp', key: ' ', code: 'Space', windowsVirtualKeyCode: 32});

  const appKeys = await cdp.evaluate(`window.__keys.splice(0)`);
  for (const entry of appKeys) {
    assert.equal(entry.prevented, true, `app shortcut ${entry.code} (ctrl=${entry.ctrl}) must call preventDefault`);
  }

  for (const [keyName, code, vk, mods] of [
    ['F5', 'F5', 116, 0],
    ['r', 'KeyR', 82, 2],
    ['t', 'KeyT', 84, 2],
    ['w', 'KeyW', 87, 2],
    ['l', 'KeyL', 76, 2],
    ['F11', 'F11', 122, 0],
    ['F12', 'F12', 123, 0],
  ]) {
    await press(keyName, code, vk, mods);
  }
  await sleep(250);
  const browserKeys = await cdp.evaluate(`window.__keys.splice(0)`);
  assert.equal(browserKeys.length, 7, `expected 7 browser key records, got ${JSON.stringify(browserKeys)}`);
  for (const entry of browserKeys) {
    assert.equal(entry.prevented, false, `browser shortcut ${entry.code} (ctrl=${entry.ctrl}) must not call preventDefault`);
  }
  assert.equal(await cdp.evaluate(`!!document.querySelector('.ctk-a11y [aria-label="Search settings"]')`), false, 'F5 must not open Brush Settings on Web');
  assert.deepEqual(cdp.errors, []);
  console.log('Browser shortcuts smoke: app shortcuts preventDefault and run; F5, Ctrl+R/T/W/L, F11, F12 are left to the browser');
} finally {
  await cdp.close();
  server.close();
}
