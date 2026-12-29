import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {deflateSync} from 'node:zlib';
import {launchChrome} from '../../../tools/cdp.mjs';
import {openDrawing} from './page.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'paper-library-smoke');
if (!process.argv.some(arg => arg.startsWith('--site='))) execFileSync('bash', ['apps/layer-web-gpu/build.sh', site, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const crcTable = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
  crcTable[i] = c >>> 0;
}
const crc32 = bytes => {
  let c = 0xffffffff;
  for (const byte of bytes) c = crcTable[(c ^ byte) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
};
const pngChunk = (type, data) => {
  const chunk = Buffer.alloc(12 + data.length);
  chunk.writeUInt32BE(data.length, 0);
  chunk.write(type, 4, 4, 'ascii');
  data.copy(chunk, 8);
  chunk.writeUInt32BE(crc32(chunk.subarray(4, 8 + data.length)), 8 + data.length);
  return chunk;
};
const encodeGrayPng = (width, height, pixels) => {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 0;
  const raw = Buffer.alloc(height * (1 + width));
  for (let y = 0; y < height; y++) {
    raw[y * (1 + width)] = 0;
    pixels.copy(raw, y * (1 + width) + 1, y * width, (y + 1) * width);
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
};
const makePaperFixture = seed => {
  const width = 32, height = 32;
  const pixels = Buffer.alloc(width * height);
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) pixels[y * width + x] = ((x * 7 + y * 11 + seed * 29) & 0xff);
  const header = Buffer.alloc(24);
  header.writeUInt32LE(width, 0);
  header.writeUInt32LE(height, 4);
  header.writeDoubleLE(300.0, 8);
  header.writeDoubleLE(300.0, 16);
  const id = createHash('sha256').update(header).update(pixels).digest('hex');
  return {id, png: Array.from(encodeGrayPng(width, height, pixels)), preview: Array.from(Buffer.alloc(96 * 96, 160))};
};
const makeTipFixture = seed => {
  const width = 32, height = 32;
  const pixels = Buffer.alloc(width * height);
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) {
    const dx = x - 15.5, dy = y - 15.5;
    pixels[y * width + x] = (dx * dx + dy * dy <= (11 + (seed % 3)) ** 2) ? 230 : 0;
  }
  const header = Buffer.alloc(8);
  header.writeUInt32LE(width, 0);
  header.writeUInt32LE(height, 4);
  const id = createHash('sha256').update('capy-tip-v1').update(header).update(pixels).digest('hex');
  return {id, png: Array.from(encodeGrayPng(width, height, pixels)), preview: Array.from(Buffer.alloc(64 * 64, 180))};
};

const releasedPaper = makePaperFixture(1);
const v2Paper = makePaperFixture(2);
const v2Tip = makeTipFixture(3);
const importedTip = makeTipFixture(7);
const importedPaper = makePaperFixture(9);
const damagedPaperId = 'a'.repeat(64);
const damagedTipId = 'b'.repeat(64);

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const pathname = new URL(request.url, 'http://localhost').pathname;
  if (pathname === '/seed.html') return response.writeHead(200, {'content-type': 'text/html'}).end('<!doctype html><title>Paper library seed</title>');
  try {
    const path = join(site, pathname.replace(/^\/$/, '/index.html'));
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');
const origin = `http://127.0.0.1:${server.address().port}`;

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900', '--force-device-scale-factor=1',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const navigate = async path => {
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: origin + path});
  await loaded;
};
const until = async (expression, step, timeout = 30000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(100);
  }
  const labels = await cdp.evaluate(`[...document.querySelectorAll('.ctk-a11y [aria-label]')].map(el => el.getAttribute('aria-label'))`);
  assert.fail(`${step}: ${expression} never held; labels=${JSON.stringify(labels.slice(-40))}`);
};
const launched = `!document.getElementById('launch') && !!document.querySelector('.ctk-a11y [role=button]')`;
const findControl = (label, {belowHeader = true} = {}) => cdp.evaluate(`(() => {
  const target = ${JSON.stringify(label)};
  const nodes = [...document.querySelectorAll('.ctk-a11y [aria-label]')];
  const matches = nodes.filter(el => {
    const l = el.getAttribute('aria-label');
    if (!(l === target || l?.startsWith(target + ' ') || l?.startsWith(target + ' ·'))) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && (!${belowHeader} || r.top >= 48);
  });
  const node = matches.findLast(el => el.getAttribute('aria-label') === target) ?? matches.at(-1);
  if (!node) return null;
  const r = node.getBoundingClientRect();
  return {x: r.left + r.width / 2, y: r.top + r.height / 2, label: node.getAttribute('aria-label')};
})()`);
const clickControl = async (label, step = label, opts = {}) => {
  const belowHeader = opts.belowHeader ?? true;
  await until(`(() => {
    const target = ${JSON.stringify(label)};
    const nodes = [...document.querySelectorAll('.ctk-a11y [aria-label]')];
    const matches = nodes.filter(el => {
      const l = el.getAttribute('aria-label');
      if (!(l === target || l?.startsWith(target + ' ') || l?.startsWith(target + ' ·'))) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && (!${belowHeader} || r.top >= 48);
    });
    const node = matches.findLast(el => el.getAttribute('aria-label') === target) ?? matches.at(-1);
    if (!node) return false;
    node.click();
    return true;
  })()`, `click ${step}`);
};
const drawStroke = async () => {
  const box = await cdp.evaluate(`(() => {
    const canvas = document.querySelector('canvas.ctk-content');
    const r = canvas.getBoundingClientRect();
    return {x: r.left + r.width * 0.55, y: r.top + r.height * 0.5};
  })()`);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: box.x - 40, y: box.y});
  await cdp.call('Input.dispatchMouseEvent', {type: 'mousePressed', x: box.x - 40, y: box.y, button: 'left', buttons: 1, clickCount: 1});
  for (let i = 1; i <= 6; i++) {
    await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: box.x - 40 + i * 16, y: box.y + i * 4, buttons: 1});
    await sleep(20);
  }
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseReleased', x: box.x + 56, y: box.y + 24, button: 'left', clickCount: 1});
  await sleep(300);
};
const dbInfo = () => cdp.evaluate(`new Promise((resolve, reject) => {
  const req = indexedDB.open('capy-paper-library');
  let absent = false;
  req.onupgradeneeded = () => { absent = true; req.transaction.abort(); };
  req.onsuccess = () => {
    const db = req.result;
    const info = {version: db.version, stores: [...db.objectStoreNames]};
    db.close();
    resolve(info);
  };
  req.onerror = () => resolve(absent ? null : {error: String(req.error)});
})`);
const resetAndSeed = async (version, papers, tips) => {
  await navigate('/seed.html');
  await cdp.evaluate(`new Promise((resolve, reject) => {
    const del = indexedDB.deleteDatabase('capy-paper-library');
    del.onsuccess = () => resolve();
    del.onerror = () => reject(del.error);
    del.onblocked = () => reject(new Error('delete blocked'));
  })`);
  await cdp.evaluate(`new Promise((resolve, reject) => {
    const req = indexedDB.open('capy-paper-library', ${version});
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains('papers')) db.createObjectStore('papers');
      if (${version} >= 2 && !db.objectStoreNames.contains('tips')) db.createObjectStore('tips');
    };
    req.onsuccess = () => {
      const db = req.result;
      const stores = ${version} >= 2 ? ['papers', 'tips'] : ['papers'];
      const tx = db.transaction(stores, 'readwrite', {durability: 'strict'});
      for (const item of ${JSON.stringify(papers)}) {
        tx.objectStore('papers').put({name: item.name, png: new Uint8Array(item.png), preview: new Uint8Array(item.preview)}, item.id);
      }
      if (${version} >= 2) {
        for (const item of ${JSON.stringify(tips)}) {
          tx.objectStore('tips').put({name: item.name, png: new Uint8Array(item.png), preview: new Uint8Array(item.preview)}, item.id);
        }
      }
      tx.oncomplete = () => { db.close(); resolve(); };
      tx.onerror = () => { db.close(); reject(tx.error); };
      tx.onabort = () => { db.close(); reject(tx.error || new Error('seed aborted')); };
    };
    req.onerror = () => reject(req.error);
  })`);
};

const openBrushSettings = async () => {
  await openDrawing(cdp);
  await until(`(() => {
    const list = document.querySelector('.ctk-a11y [role=list][aria-label="Tool Set"]');
    if (!list) return false;
    const lr = list.getBoundingClientRect();
    const nodes = [...document.querySelectorAll('.ctk-a11y [role=button][aria-description="Selected"]')];
    const row = nodes.find(el => {
      const r = el.getBoundingClientRect();
      return r.left >= lr.left && r.right <= lr.right && r.top >= lr.top + 32 && r.bottom <= lr.bottom && r.height >= 36;
    });
    if (!row) return false;
    row.click();
    return true;
  })()`, 'click selected brush row in Tool Set');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Search settings"]')`, 'Brush Settings opened');
};

const openLibrary = async (section, all) => {
  await clickControl(section);
  await clickControl(all);
  await clickControl('Imported');
};

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});

  await resetAndSeed(1, [
    {id: releasedPaper.id, name: 'Released Paper', png: releasedPaper.png, preview: releasedPaper.preview},
    {id: damagedPaperId, name: 'Broken Paper', png: [], preview: [1, 2, 3]},
  ], []);
  await navigate('/');
  await until(launched, 'v1.1.3 launch');
  await openBrushSettings();
  await openLibrary('Texture', 'All textures');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Released Paper"]')`, 'v1.1.3 paper listed');
  assert.equal(await findControl('Broken Paper'), null, 'damaged v1.1.3 paper dropped alone');
  const v1State = await dbInfo();
  assert.deepEqual(v1State, {version: 1, stores: ['papers']}, 'reading v1.1.3 DB never upgrades or writes');
  await clickControl('Released Paper');
  await sleep(300);
  await clickControl('Close', 'close Brush Settings');
  await drawStroke();
  assert.deepEqual(await dbInfo(), {version: 1, stores: ['papers']}, 'painting with v1.1.3 paper keeps DB at v1');

  await resetAndSeed(2, [
    {id: v2Paper.id, name: 'Grain Paper', png: v2Paper.png, preview: v2Paper.preview},
    {id: damagedPaperId, name: 'Damaged Paper', png: [], preview: []},
  ], [
    {id: v2Tip.id, name: 'Star Tip', png: v2Tip.png, preview: v2Tip.preview},
    {id: damagedTipId, name: 'Damaged Tip', png: [], preview: []},
  ]);
  await navigate('/');
  await until(launched, '92dcf575d launch');
  await openBrushSettings();
  await clickControl('Engine');
  await clickControl('Stamp', 'switch to Stamp engine');
  await clickControl('Tip');
  await openLibrary('Image', 'All tips');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Star Tip"]')`, 'v2 tip listed');
  assert.equal(await findControl('Damaged Tip'), null, 'damaged tip dropped alone');
  await clickControl('Star Tip');
  await sleep(250);
  await openLibrary('Texture', 'All textures');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Grain Paper"]')`, 'v2 paper listed');
  assert.equal(await findControl('Damaged Paper'), null, 'damaged paper dropped alone');
  await clickControl('Grain Paper');
  await sleep(250);
  await clickControl('Close', 'close Brush Settings after v2 select');
  await drawStroke();

  await openBrushSettings();
  await clickControl('Tip');
  await clickControl('Image', 'tip shape Image for import');
  await cdp.evaluate(`window.showOpenFilePicker = async () => [{
    getFile: async () => new File([new Uint8Array(${JSON.stringify(importedTip.png)})], 'Imported Tip.png', {type: 'image/png'})
  }];`);
  await clickControl('Import tip image');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Imported Tip"]')`, 'imported tip listed');

  await clickControl('Texture');
  await cdp.evaluate(`window.showOpenFilePicker = async () => [{
    getFile: async () => new File([new Uint8Array(${JSON.stringify(importedPaper.png)})], 'Imported Grain.png', {type: 'image/png'})
  }];`);
  await clickControl('Import texture image');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Imported Grain"]')`, 'imported texture listed');

  await navigate('/');
  await until(launched, 'relaunch after imports');
  await openBrushSettings();
  await clickControl('Engine');
  await clickControl('Stamp', 'switch to Stamp engine after reload');
  await clickControl('Tip');
  await openLibrary('Image', 'All tips');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Imported Tip"]')`, 'imported tip persists across reload');
  await openLibrary('Texture', 'All textures');
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Imported Grain"]')`, 'imported texture persists across reload');
  assert.deepEqual(cdp.errors, []);
  console.log('Paper library smoke: v1.1.3 v1 DB preserved read-only, v2 papers/tips loaded with damaged entries dropped alone, and web tip/paper imports persist across reload');
} finally {
  await cdp.close();
  server.close();
}
