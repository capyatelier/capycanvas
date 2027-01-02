import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {control, gallerySettled, guarded, pressAt} from './page.mjs';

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
const press = async (pattern, step) => pressAt(cdp, await until(control(pattern), step));
const starters = ['Architectonic.capy', 'Still life.capy', 'Suspension bridge.capy'];
const drawings = `(async () => {
  const gallery = await (await navigator.storage.getDirectory()).getDirectoryHandle('capy-gallery');
  const names = [];
  for await (const [name, entry] of gallery.entries())
    if (entry.kind === 'file' && name.endsWith('.capy') && (await entry.getFile()).size > 0) names.push(name);
  return names.sort();
})().catch(() => [])`;
const written = `${drawings}.then(names => names.filter(name => !${JSON.stringify(starters)}.includes(name)))`;
const cards = `[...document.querySelectorAll('.ctk-a11y [role=gridcell]')].map(card => card.getAttribute('aria-label'))`;
const load = async () => {
  const loaded = cdp.once('Page.loadEventFired', 60000, cdp.session);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until(`!document.getElementById('launch') && !!document.querySelector('.ctk-a11y [role=button]')`, 'launch');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
};
const openTab = async () => {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Page.bringToFront');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await load();
  return cdp.session;
};
const show = async tab => {
  cdp.session = tab;
  await cdp.call('Page.bringToFront');
};
const paintAndLeave = async () => {
  const before = await cdp.evaluate(drawings);
  await until(control(/^New(?: drawing)?$/), 'the gallery offers New');
  await until(gallerySettled, 'the gallery reveal settles');
  await cdp.settle();
  await press(/^New(?: drawing)?$/, 'the gallery still offers New');
  await press(/^Create$/, 'New opens the New drawing dialog');
  await until(control(/^Drawing canvas$/), 'New opens a canvas');
  await new Promise(resolve => setTimeout(resolve, 1000));
  const [x, y] = [600, 400], mouse = params => cdp.call('Input.dispatchMouseEvent', params);
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  for (let step = 1; step <= 20; step++) {
    await mouse({type: 'mouseMoved', x: x + step * 8, y: y + step * 4, button: 'left', buttons: 1});
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  await mouse({type: 'mouseReleased', x: x + 160, y: y + 80, button: 'left', buttons: 0, clickCount: 1});
  await until(guarded, 'the stroke is not yet in the recovery copy', 10000);
  await until(`!${guarded}`, 'the stroke moves into the recovery copy');
  await press(/^Gallery(?:$|[ …(])/, 'the canvas offers Gallery');
  await until(`${cards}.some(card => /^Untitled 1, .*, Unsaved$/.test(card))`, 'the card of the drawing says Unsaved');
  await new Promise(resolve => setTimeout(resolve, 5000));
  assert.deepEqual(await cdp.evaluate(drawings), before, 'leaving the canvas writes no file');
  assert.equal(await cdp.evaluate(guarded), false, 'the unsaved drawing is safe in the recovery copy');
  await press(/^Unsaved$/, 'the gallery lists unsaved drawings');
};
const unsaved = async (count, step) => {
  await until(control(new RegExp(`^Unsaved \\(${count}\\)$`)), step);
  assert.equal(await cdp.evaluate(`${cards}.length`), count, step);
};
const saveAll = async (files, step) => {
  await press(/^Save All$/, 'the unsaved drawings offer Save All');
  await until(`${written}.then(names => names.length >= ${files})`, step, 30000);
  await unsaved(0, 'a saved drawing leaves the unsaved ones');
  assert.equal((await cdp.evaluate(written)).length, files, step);
};
try {
  const first = await openTab();
  await until(`${drawings}.then(names => names.length === ${starters.length})`, 'a fresh gallery fills with the starter drawings');
  assert.deepEqual(await cdp.evaluate(drawings), starters, 'the starter drawings keep their names');
  await paintAndLeave();
  await unsaved(1, 'the first tab lists its drawing');
  const second = await openTab();
  await paintAndLeave();
  await unsaved(1, 'the second tab lists only its own drawing');
  await show(first);
  await unsaved(1, 'the first tab still lists only its own drawing');

  await show(second);
  await saveAll(1, 'Save All in the second tab writes only its own drawing');
  const [other] = await cdp.evaluate(written);
  await show(first);
  await unsaved(1, 'the drawing of the first tab stays unsaved');
  await saveAll(2, 'Save All in the first tab writes its drawing, whose tiles are in the recovery copy');
  const own = (await cdp.evaluate(written)).find(name => name !== other);

  await load();
  const card = new RegExp(`^${own.replace('.capy', '')}, (?!.*Unsaved$)`);
  await until(gallerySettled, 'the gallery comes back after a reload');
  await press(card, 'the saved drawing is in the gallery after a reload');
  await until(control(/^Drawing canvas$/), 'the saved drawing opens');
  const title = name => control(new RegExp(`^${name} — Capy Canvas$`));
  await until(title(own.replace('.capy', '')), 'the opened drawing counts as saved');
  await until(`document.querySelector('.ctk-a11y [aria-label^="Undo"]')?.getAttribute('aria-disabled') !== 'true'`, 'the undo steps come back after a reload', 20000);
  await press(/^Undo/, 'the canvas offers Undo');
  await until(title('• ' + own.replace('.capy', '')), 'undoing the stroke changes the saved drawing');
  await cdp.evaluate(`navigator.storage.getDirectory().then(root => root.getDirectoryHandle('capy-gallery')).then(gallery => gallery.removeEntry(${JSON.stringify(own)}))`);
  assert.deepEqual(await cdp.evaluate(written), [other], 'the file of the open drawing is gone');
  for (const type of ['rawKeyDown', 'keyUp']) await cdp.call('Input.dispatchKeyEvent', {type, modifiers: 2, key: 's', code: 'KeyS', windowsVirtualKeyCode: 83});
  await until(title(own.replace('.capy', '')), 'Ctrl+S saves a drawing whose file is gone');
  assert.deepEqual(await cdp.evaluate(written), [other, own].sort(), 'the file is there again under its name');
  assert.deepEqual(cdp.errors, []);
  console.log(`Gallery save smoke: leaving a canvas writes no file and its card says Unsaved, two tabs list and save only their own drawing (${other}, ${own}), after a reload the saved drawing opens with its undo, and a save makes its removed file again`);
} finally {
  await cdp.close();
  server.close();
}
