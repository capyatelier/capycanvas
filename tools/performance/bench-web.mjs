import {spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {parseArgs} from 'node:util';
import {connectTab, launchChrome} from '../cdp.mjs';

const {values: options} = parseArgs({options: {
  site: {type: 'string'}, output: {type: 'string'}, host: {type: 'string'}, port: {type: 'string', default: '0'}, devtools: {type: 'string'},
}});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json',
  '.webmanifest': 'application/manifest+json', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png'};
const READY = {minAcquires: 12, quietMs: 500, settleMs: 1000, timeoutMs: 120000};
const PHASES = [
  {id: 'draw.pen', seconds: 5},
  {id: 'nav.pan', seconds: 4},
  {id: 'ui.hover', seconds: 3},
];

const server = createServer(async (request, response) => {
  const pathname = new URL(request.url, 'http://localhost').pathname;
  const path = join(options.site, pathname === '/' ? '/index.html' : pathname);
  const body = pathname === '/blank' ? '' : await readFile(path).catch(() => null);
  if (body === null) response.writeHead(404).end();
  else response.writeHead(200, {'content-type': types[extname(path)] || 'text/html', 'cache-control': 'no-store'}).end(body);
}).listen(Number(options.port), '127.0.0.1');
await once(server, 'listening');
const origin = `http://127.0.0.1:${server.address().port}`;

const probe = `window.bench = {acquires: [], submits: []};
  const current = GPUCanvasContext.prototype.getCurrentTexture;
  GPUCanvasContext.prototype.getCurrentTexture = function () { bench.acquires.push([this.canvas.className, performance.now()]); return current.call(this); };
  const submit = GPUQueue.prototype.submit;
  GPUQueue.prototype.submit = function (buffers) { const begin = performance.now(); const result = submit.call(this, buffers);
    this.onSubmittedWorkDone().then(() => bench.submits.push([begin, performance.now()])); return result; };`;

const ready = `new Promise((resolve, reject) => { const start = performance.now(); let seen = 0, since = start; (function poll() {
  const now = performance.now(), count = bench.acquires.length;
  if (count !== seen) { seen = count; since = now; }
  if (!document.getElementById('launch') && count >= ${READY.minAcquires} && now - since >= ${READY.quietMs}) resolve(Math.round(now - start));
  else if (now - start > ${READY.timeoutMs}) reject(Error('launch never finished ' + JSON.stringify({launch: !!document.getElementById('launch'),
    acquires: count, visible: document.visibilityState, gpu: !!navigator.gpu, text: document.body.innerText.slice(0, 300)})));
  else setTimeout(poll, 50); })(); })`;

async function openBrowser() {
  if (options.host === 'android') {
    const closeOwnTabs = async () => {
      for (const tab of await (await fetch(`${options.devtools}/json/list`)).json())
        if (tab.type === 'page' && tab.url.startsWith(origin)) await fetch(`${options.devtools}/json/close/${tab.id}`).catch(() => {});
    };
    await closeOwnTabs();
    const opened = spawnSync(process.env.ADB, ['shell', 'am', 'start', '-a', 'android.intent.action.VIEW', '-d', `${origin}/blank`, '-p', 'com.android.chrome']);
    if (opened.status) throw Error(`Chrome would not open ${origin}/blank: ${opened.stderr}`);
    const cdp = await connectTab(options.devtools, tab => tab.type === 'page' && tab.url.startsWith(origin), {timeout: 120000});
    await cdp.call('Network.enable');
    await cdp.call('Network.setCacheDisabled', {cacheDisabled: true});
    await cdp.call('Storage.clearDataForOrigin', {origin, storageTypes: 'all'});
    return {cdp, close: async () => { await cdp.close(); await closeOwnTabs(); }};
  }
  const cdp = await launchChrome(['--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1200,680', '--force-device-scale-factor=2',
    '--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'], {timeout: 120000});
  await cdp.attachPage();
  return {cdp, close: () => cdp.close()};
}

const {cdp, close} = await openBrowser();
const raw = {phases: []};
try {
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Performance.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: probe});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `${origin}/`});
  await loaded;
  raw.ready_ms = await cdp.evaluate(ready);
  await sleep(READY.settleMs);
  raw.viewport = await cdp.evaluate('({width: innerWidth, height: innerHeight, ratio: devicePixelRatio, visible: document.visibilityState})');
  const {width, height} = raw.viewport;
  const now = () => cdp.evaluate('performance.now()');
  const busy = async () => (await cdp.call('Performance.getMetrics')).metrics.find(metric => metric.name === 'TaskDuration').value;
  const mouse = parameters => cdp.call('Input.dispatchMouseEvent', parameters);
  const touch = (type, touchPoints) => cdp.call('Input.dispatchTouchEvent', {type, touchPoints});
  const drive = {
    async 'draw.pen'(seconds) {
      const [x, y, rx, ry] = [width / 2, height / 2, Math.min(150, width / 5), Math.min(110, height / 5)];
      await mouse({type: 'mouseMoved', x: x + rx, y, pointerType: 'pen'});
      await mouse({type: 'mousePressed', x: x + rx, y, button: 'left', buttons: 1, clickCount: 1, pointerType: 'pen', force: 0.5});
      const begin = await now(), start = Date.now();
      for (let i = 0; Date.now() - start < seconds * 1000; i++) {
        const angle = i * 0.05;
        await mouse({type: 'mouseMoved', x: x + rx * Math.cos(angle), y: y + ry * Math.sin(angle * 1.3), button: 'left', buttons: 1, pointerType: 'pen', force: 0.5});
        await sleep(4);
      }
      const end = await now();
      await mouse({type: 'mouseReleased', x, y, button: 'left', clickCount: 1, pointerType: 'pen'});
      return [begin, end];
    },
    async 'nav.pan'(seconds) {
      const points = shift => [{x: width / 2 - 100 + shift, y: height / 2, id: 1}, {x: width / 2 + 100 + shift, y: height / 2, id: 2}];
      await touch('touchStart', points(0));
      const begin = await now(), start = Date.now();
      for (let i = 0; Date.now() - start < seconds * 1000; i++) {
        await touch('touchMove', points(Math.min(120, width / 8) * Math.sin(i * 0.04)));
        await sleep(8);
      }
      const end = await now();
      await touch('touchEnd', []);
      return [begin, end];
    },
    async 'ui.hover'(seconds) {
      const begin = await now(), start = Date.now();
      for (let i = 0; Date.now() - start < seconds * 1000; i++) {
        await mouse({type: 'mouseMoved', x: 20 + (i * 7) % 300, y: 24});
        await sleep(16);
      }
      return [begin, await now()];
    },
  };
  for (const {id, seconds} of PHASES) {
    const started = Date.now(), before = await busy();
    const [begin, end] = await drive[id](seconds);
    const after = await busy();
    raw.phases.push({id, begin_ms: begin, end_ms: end, task_seconds: after - before, wall_seconds: (Date.now() - started) / 1000});
    await sleep(500);
  }
  Object.assign(raw, await cdp.evaluate('({acquires: bench.acquires, submits: bench.submits})'));
  raw.errors = cdp.errors;
} finally {
  await close();
  server.close();
}
await mkdir(options.output, {recursive: true});
await writeFile(join(options.output, 'raw.json'), JSON.stringify(raw));
console.log(`ready after ${raw.ready_ms} ms; ${raw.acquires.length} swapchain acquires; ${raw.errors.length} page errors`);
