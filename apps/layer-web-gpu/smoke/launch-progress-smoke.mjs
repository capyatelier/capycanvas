import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {gzipSync} from 'node:zlib';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(target, 'launch-progress-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const html = await readFile(join(out, 'index.html'), 'utf8');
const theme = name => html.match(new RegExp(`:root\\[data-theme="dark"\\]\\[data-launch-view="gallery"\\] \\{[^}]*--launch-${name}: #(\\w{6})`))[1].match(/../g).map(pair => parseInt(pair, 16));
const [background, track, fill] = ['background', 'track', 'fill'].map(theme);
const downloadEnd = Number(html.match(/--launch-download-end: ([\d.]+)/)[1]);
const wasmEnd = Number(html.match(/--launch-wasm-end: ([\d.]+)/)[1]);
const wasm = await readFile(join(out, 'pkg/layer_web_gpu_bg.wasm'));
const compressed = gzipSync(wasm, {level: 1});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
let encoding = 'identity';
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    let body = await readFile(path);
    const headers = {'content-type': types[extname(path)] || 'application/octet-stream', 'cache-control': 'max-age=600'};
    if (path.endsWith('index.html')) body = Buffer.from(body.toString().replace('<main id="launch">', `<main id="launch" data-wasm-bytes="${wasm.length}">`));
    if (path.endsWith('.wasm') && encoding === 'gzip') [body, headers['content-encoding']] = [compressed, 'gzip'];
    response.writeHead(200, {...headers, 'content-length': body.length}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});

const probe = `localStorage.clear();
  window.launchTrace = [];
  window.presents = 0;
  const current = GPUCanvasContext.prototype.getCurrentTexture;
  GPUCanvasContext.prototype.getCurrentTexture = function () { window.presents++; return current.call(this); };
  (function frame(time) {
    const launch = document.getElementById('launch'), bar = document.getElementById('launch-bar');
    if (launch && bar) {
      const box = bar.getBoundingClientRect();
      window.launchBar = {x: box.left, y: box.top, width: box.width, height: box.height};
      window.launchTrace.push([time, Number(launch.style.getPropertyValue('--launch-progress') || 0), box.top - innerHeight / 2, box.height]);
    } else if (window.launchTrace.length && !window.launchGone) window.launchGone = {time, presents: window.presents};
    requestAnimationFrame(frame);
  })(0);`;

const fillWidth = (png, bar, colors) => cdp.evaluate(`(async () => {
  const image = new Image();
  image.src = 'data:image/png;base64,${png}';
  await image.decode();
  const context = new OffscreenCanvas(image.width, image.height).getContext('2d', {willReadFrequently: true});
  context.drawImage(image, 0, 0);
  const scale = image.width / innerWidth, bar = ${JSON.stringify(bar)}, colors = ${JSON.stringify(colors)};
  const row = Math.round((bar.y + bar.height / 2) * scale);
  const distance = (a, b) => a.reduce((sum, value, index) => sum + (value - b[index]) ** 2, 0);
  let filled = 0;
  for (let x = Math.round(bar.x * scale); x < Math.round((bar.x + bar.width) * scale); x++) {
    const pixel = Array.from(context.getImageData(x, row, 1, 1).data.slice(0, 3));
    if (distance(pixel, colors.fill) < distance(pixel, colors.track)) filled++; else break;
  }
  const corner = Array.from(context.getImageData(4, 4, 1, 1).data.slice(0, 3));
  return {filled: filled / scale, width: bar.width, corner};
})()`);

const run = async (name, {throttle, expectDownload}) => {
  encoding = name.includes('gzip') ? 'gzip' : 'identity';
  await cdp.call('Network.setCacheDisabled', {cacheDisabled: !name.includes('cached')});
  await cdp.call('Network.emulateNetworkConditions', throttle
    ? {offline: false, latency: 20, downloadThroughput: Math.round((encoding === 'gzip' ? compressed.length : wasm.length) / 5), uploadThroughput: -1}
    : {offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1});
  await cdp.call('Page.navigate', {url: 'about:blank'});
  const {identifier} = await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: probe});
  const loaded = cdp.once('Page.loadEventFired', 120000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/?${name}`});
  await loaded;
  const samples = [];
  const started = Date.now();
  while (Date.now() - started < 90000) {
    const state = await cdp.evaluate('({gone: !!window.launchGone, bar: window.launchBar || null})');
    if (state.gone) break;
    if (state.bar) {
      const shot = (await cdp.call('Page.captureScreenshot', {format: 'png'})).data;
      const drawn = await fillWidth(shot, state.bar, {fill, track});
      if (!(await cdp.evaluate('!!window.launchGone'))) samples.push({time: Date.now() - started, ...drawn});
    }
    await sleep(50);
  }
  await cdp.call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
  const trace = await cdp.evaluate('window.launchTrace');
  const gone = await cdp.evaluate('window.launchGone');
  assert.ok(gone, `${name}: the launch cover never handed off`);
  assert.ok(gone.presents > 0, `${name}: the page handed off before the app presented a frame`);
  assert.ok(trace.length > 0 && trace.every(([, , , height]) => height > 0), `${name}: the bar never showed`);
  const values = trace.map(entry => entry[1]);
  assert.ok(values.every((value, index) => index === 0 || value >= values[index - 1]), `${name}: progress is not monotonic: ${values}`);
  assert.ok(new Set(trace.map(entry => Math.round(entry[2]))).size === 1, `${name}: the bar moved`);
  assert.ok(Math.max(...values) >= downloadEnd * 0.99, `${name}: progress ${Math.max(...values)} never passed the download segment`);
  assert.ok(Math.max(...values) <= wasmEnd + 1e-9, `${name}: the page bar passed its segment`);
  if (expectDownload) {
    assert.ok(values.some(value => value > 0.05 && value < downloadEnd - 0.05), `${name}: no sample inside the download segment: ${values.map(value => value.toFixed(2))}`);
  }
  const widths = samples.map(sample => sample.filled);
  assert.ok(widths.every((width, index) => index === 0 || width >= widths[index - 1] - 1), `${name}: the drawn bar shrank: ${widths}`);
  if (expectDownload) assert.ok(widths.at(-1) >= samples[0].width * downloadEnd * 0.5, `${name}: the drawn bar stopped at ${widths.at(-1)} of ${samples[0].width}`);
  for (const sample of samples) assert.deepEqual(sample.corner, background, `${name}: blank frame during the splash at ${sample.time} ms`);
  return {name, samples: samples.length};
};

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Network.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Emulation.setEmulatedMedia', {features: [{name: 'prefers-color-scheme', value: 'dark'}]});
  const results = [];
  results.push(await run('throttled identity', {throttle: true, expectDownload: true}));
  results.push(await run('throttled gzip', {throttle: true, expectDownload: true}));
  results.push(await run('cached', {throttle: false, expectDownload: false}));
  assert.deepEqual(cdp.errors, []);
  console.log(`Launch progress smoke: ${results.map(result => `${result.name} ${result.samples} samples`).join(', ')}; the bar rose monotonically through the download and compile segments and the page handed off only after the app presented a frame`);
} finally {
  await cdp.close();
  server.close();
}
