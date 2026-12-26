import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(process.env.CARGO_TARGET_DIR || join(root, 'target'), 'svg-export-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.wasm': 'application/wasm',
  '.json': 'application/json',
  '.webmanifest': 'application/manifest+json',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const workers = [];
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900', '--force-device-scale-factor=1',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
  if (event.method === 'Runtime.exceptionThrown')
    cdp.report(event.params.exceptionDetails.exception?.description || event.params.exceptionDetails.text);
  if (event.method === 'Target.attachedToTarget' && event.params.targetInfo.type === 'worker')
    workers.push(event.params.targetInfo.title);
}});

const mouse = (type, x, y, buttons = 0) => cdp.call('Input.dispatchMouseEvent', {
  type, x, y, button: type === 'mouseMoved' && !buttons ? 'none' : 'left', buttons, clickCount: 1,
});
const tap = async (x, y) => {
  await mouse('mouseMoved', x, y);
  await sleep(60);
  await mouse('mousePressed', x, y, 1);
  await sleep(60);
  await mouse('mouseReleased', x, y, 0);
};
const drag = async (...points) => {
  await mouse('mouseMoved', ...points[0]);
  await sleep(80);
  await mouse('mousePressed', ...points[0], 1);
  for (const point of points.slice(1)) { await sleep(35); await mouse('mouseMoved', ...point, 1); }
  await sleep(60);
  await mouse('mouseReleased', ...points.at(-1));
};
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 50) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(50);
  }
  const labels = await cdp.evaluate(`[...document.querySelectorAll('.ctk-a11y [aria-label]')].map(el => el.getAttribute('role') + ':' + el.getAttribute('aria-label'))`);
  assert.fail(`${step}: ${expression} never held; labels=${JSON.stringify(labels.slice(-40))}`);
};
const control = (role, pattern) => `(() => {
  const selector = ${role ? JSON.stringify(`.ctk-a11y [role=${role}][aria-label]`) : JSON.stringify('.ctk-a11y [aria-label]')};
  const found = [...document.querySelectorAll(selector)].find(element => {
    const box = element.getBoundingClientRect();
    return ${pattern}.test(element.getAttribute('aria-label')) && box.width > 0 && box.height > 0;
  });
  if (!found) return null;
  const {x, y, width, height} = found.getBoundingClientRect();
  return [x + width / 2, y + height / 2];
})()`;
const tapControl = async (role, pattern, step) => {
  const [x, y] = await until(control(role, pattern), step);
  await tap(x, y);
};
const pngChunkTypes = bytes => {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  assert.deepEqual(bytes.subarray(0, 8), signature, 'embedded image must be a valid PNG');
  const chunks = [];
  for (let offset = 8; offset + 12 <= bytes.length;) {
    const len = bytes.readUInt32BE(offset);
    chunks.push(bytes.subarray(offset + 4, offset + 8).toString('ascii'));
    offset += 12 + len;
  }
  return chunks;
};

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Target.setAutoAttach', {autoAttach: true, waitForDebuggerOnStart: false, flatten: true});
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `
    window.__savedFiles = [];
    window.showSaveFilePicker = async (options = {}) => {
      const name = options.suggestedName || 'drawing.svg';
      const chunks = [];
      return {
        name,
        getFile: async () => new File([], name),
        createWritable: async () => ({
          write: async data => {
            if (data instanceof Uint8Array) chunks.push(new Uint8Array(data));
            else if (data instanceof ArrayBuffer) chunks.push(new Uint8Array(data));
            else if (ArrayBuffer.isView(data)) chunks.push(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
            else if (typeof data === 'string') chunks.push(new TextEncoder().encode(data));
          },
          close: async () => {
            const total = chunks.reduce((sum, part) => sum + part.length, 0);
            const merged = new Uint8Array(total);
            let offset = 0;
            for (const part of chunks) { merged.set(part, offset); offset += part.length; }
            window.__savedFiles.push({
              name,
              suggestedName: options.suggestedName || '',
              size: total,
              text: new TextDecoder().decode(merged),
            });
          },
        }),
      };
    };
  `});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until(`!document.getElementById('launch') && Boolean(document.querySelector('.ctk-a11y [role=button]'))`, 'the app starts');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await sleep(500);

  while (!await cdp.evaluate(control('button', /^Create$/))) {
    await tapControl('button', /^New(?: drawing)?$/, 'the gallery offers New');
    await sleep(300);
  }
  await tapControl('button', /^Create$/, 'New opens the New drawing dialog');
  const [cx, cy] = await until(control(null, /^Drawing canvas$/), 'New opens a canvas');
  await sleep(1000);

  await tapControl('button', /^Pen \(P\)/, 'the Pen is in the toolbar');
  await sleep(250);
  await drag([cx - 80, cy - 40], [cx + 80, cy - 40], [cx + 80, cy + 40], [cx - 80, cy + 40]);
  await sleep(800);

  await tapControl('button', /^File$/, 'the title bar offers File');
  await tapControl('menuitem', /^Export…$/, 'File menu offers Export…');
  await until(`Boolean(document.querySelector('.ctk-a11y [role=dialog][aria-label="Export image"]'))`, 'Export opens the Export image dialog');
  await tapControl('combobox', /^Format$/, 'Export dialog offers Format');
  await tapControl('menuitemradio', /^SVG$/, 'Format menu offers SVG');
  await sleep(200);
  await tapControl('button', /^Choose File…$/, 'Export dialog offers Choose File…');

  let saved;
  for (let waited = 0; waited < 90000; waited += 100) {
    saved = await cdp.evaluate(`window.__savedFiles[0] || null`);
    if (saved) break;
    const exportOpen = await cdp.evaluate(`Boolean(document.querySelector('.ctk-a11y [role=dialog][aria-label="Export image"]'))`);
    if (!exportOpen) {
      const promptButton = await cdp.evaluate(control('button', /^Choose File…$/));
      if (promptButton) {
        await tap(...promptButton);
        await sleep(300);
      }
    }
    await sleep(100);
  }
  assert.ok(saved, 'SVG export saved a file through showSaveFilePicker');
  assert.ok(saved.suggestedName.endsWith('.svg'), `suggestedName must end in .svg: ${saved.suggestedName}`);
  assert.ok(saved.text.startsWith('<svg '), 'saved output starts with <svg');
  assert.ok(saved.text.trimEnd().endsWith('</svg>'), 'saved output ends with </svg>');
  assert.match(saved.text, /viewBox="0 0 \d+ \d+"/, 'saved SVG includes canvas viewBox');
  assert.match(saved.text, /<rect x="0" y="0" width="\d+" height="\d+" fill="#ffffff"\/>/, 'flat paper stays a rect');

  const match = saved.text.match(/href="data:image\/png;base64,([A-Za-z0-9+/=]+)"/);
  assert.ok(match, 'painted stroke is embedded as a base64 PNG image');
  const pngBytes = Buffer.from(match[1], 'base64');
  const chunks = pngChunkTypes(pngBytes);
  for (const forbidden of ['eXIf', 'iTXt', 'tEXt', 'zTXt', 'pHYs']) {
    assert.ok(!chunks.includes(forbidden), `embedded PNG must not contain ${forbidden} (chunks: ${chunks.join(', ')})`);
  }
  assert.ok(workers.includes('capy-export'), `SVG picture encoded in capy-export worker (workers: ${workers.join(', ') || 'none'})`);
  assert.deepEqual(cdp.errors, []);
  console.log(`SVG export smoke: saved ${saved.suggestedName} (${saved.size} bytes, embedded PNG ${pngBytes.length} bytes, worker capy-export)`);
} finally {
  await cdp.close();
  server.close();
}
