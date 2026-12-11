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
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'gallery-save-smoke');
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

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 100));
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
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const press = async ([x, y]) => {
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  await new Promise(resolve => setTimeout(resolve, 60));
  await mouse({type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1});
};
const guarded = `(() => { const event = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(event); return event.defaultPrevented; })()`;
const starters = ['Architectonic.capy', 'Still life.capy', 'Suspension bridge.capy'];
const drawings = `(async () => {
  const gallery = await (await navigator.storage.getDirectory()).getDirectoryHandle('capy-gallery');
  const names = [];
  for await (const [name, entry] of gallery.entries())
    if (entry.kind === 'file' && name.endsWith('.capy') && (await entry.getFile()).size > 0) names.push(name);
  return names.sort();
})().catch(() => [])`;
const published = `${drawings}.then(names => names.find(name => !${JSON.stringify(starters)}.includes(name)) ?? null)`;
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Page.bringToFront');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until(`!document.getElementById('launch') && !!document.querySelector('.ctk-a11y [role=button]')`, 'launch');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await until(`${drawings}.then(names => names.length === ${starters.length})`, 'a fresh gallery fills with the starter drawings');
  assert.deepEqual(await cdp.evaluate(drawings), starters, 'the starter drawings keep their names');
  const newDrawing = await until(control(/^New(?: drawing)?$/), 'the gallery offers New');
  await new Promise(resolve => setTimeout(resolve, 2000));
  await cdp.settle();
  await press(newDrawing);
  await press(await until(control(/^Create$/, false), 'New opens the New drawing dialog'));
  await until(`[...document.querySelectorAll('.ctk-a11y [aria-label]')].some(element => element.getAttribute('aria-label') === 'Drawing canvas')`, 'New opens a canvas');
  await new Promise(resolve => setTimeout(resolve, 1000));
  const [x, y] = [600, 400];
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  for (let step = 1; step <= 20; step++) {
    await mouse({type: 'mouseMoved', x: x + step * 8, y: y + step * 4, button: 'left', buttons: 1});
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  await mouse({type: 'mouseReleased', x: x + 160, y: y + 80, button: 'left', buttons: 0, clickCount: 1});
  await until(guarded, 'the stroke is not yet in the recovery copy', 10000);
  await until(`!${guarded}`, 'the stroke moves into the recovery copy');
  assert.equal(await cdp.evaluate(published), null, 'nothing is published before leaving');
  await press(await until(control(/^Gallery(?:$|[ …(])/), 'the canvas offers Gallery'));
  const name = await until(published, 'leaving publishes the drawing whose tiles are in the recovery copy', 30000);
  assert.deepEqual(cdp.errors, []);
  console.log(`Gallery save smoke: a fresh gallery holds the starter drawings, and leaving publishes ${name} after its stroke moved into the recovery copy`);
} finally {
  await cdp.close();
  server.close();
}
