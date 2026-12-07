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
const out = prebuilt || join(target, 'splash-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const html = await readFile(join(out, 'index.html'), 'utf8');
const tokens = Object.fromEntries(['dark', 'light'].map(theme => {
  const rule = html.match(new RegExp(`:root\\[data-theme="${theme}"\\] \\{[^}]*\\}`))[0];
  const [background, mark, notice] = ['background', 'mark', 'notice'].map(name => rule.match(new RegExp(`--launch-${name}: #(\\w{6})`))[1].match(/../g).map(pair => parseInt(pair, 16)));
  return [theme, {background, mark, notice}];
}));
const hintKey = html.match(/localStorage\.getItem\("([^"]+)"\)/)[1];
const preferencesKey = 'layer.preferences.v1';

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const scenarios = [
  {name: 'system dark with the hint light', system: 'dark', preference: 'light', hint: 'light', theme: 'light'},
  {name: 'system light with the hint dark', system: 'light', preference: 'dark', hint: 'dark', theme: 'dark'},
  {name: 'system dark with no hint', system: 'dark', preference: null, hint: null, theme: 'dark'},
  {name: 'system light with no hint', system: 'light', preference: null, hint: null, theme: 'light'},
];
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const channels = rgb => rgb.match(/\d+/g).slice(0, 3).map(Number);
const luminance = ([r, g, b]) => (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
let held;
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Fetch.requestPaused') held = event.params.requestId;
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const shot = async () => (await cdp.call('Page.captureScreenshot', {format: 'png'})).data;
const pixels = (png, mark) => cdp.evaluate(`(async () => {
  const image = new Image();
  image.src = 'data:image/png;base64,${png}';
  await image.decode();
  const context = new OffscreenCanvas(image.width, image.height).getContext('2d', {willReadFrequently: true});
  context.drawImage(image, 0, 0);
  const scale = image.width / innerWidth;
  const at = (x, y) => Array.from(context.getImageData(Math.round(x * scale), Math.round(y * scale), 1, 1).data.slice(0, 3));
  const background = at(4, 4);
  const distance = pixel => pixel.reduce((sum, value, index) => sum + (value - background[index]) ** 2, 0);
  let ink = background;
  for (let y = ${mark.top}; y < ${mark.top + mark.height}; y += 2)
    for (let x = ${mark.left}; x < ${mark.left + mark.width}; x += 2) { const pixel = at(x, y); if (distance(pixel) > distance(ink)) ink = pixel; }
  return {background, ink};
})()`);
const waitFor = (expression, message) => cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
  if (${expression}) resolve();
  else if (performance.now() - start > 90000) reject(Error(${JSON.stringify(message)})); else setTimeout(poll, 50); })(); })`);
const seed = ({preference, hint}) => `localStorage.clear();
  ${preference ? `localStorage.setItem('${preferencesKey}', JSON.stringify({theme: '${preference}'}));` : ''}
  ${hint ? `localStorage.setItem('${hintKey}', '${hint}');` : ''}
  window.presents = new Map();
  const current = GPUCanvasContext.prototype.getCurrentTexture;
  GPUCanvasContext.prototype.getCurrentTexture = function () { window.presents.set(this.canvas, (window.presents.get(this.canvas) || 0) + 1); return current.call(this); };
  window.frames = [];
  (function sample() {
    const content = document.querySelector('canvas.ctk-content');
    if (document.readyState !== 'loading') window.frames.push({splash: document.getElementById('launch') !== null, app: content !== null && (window.presents.get(content) || 0) > 0});
    requestAnimationFrame(sample);
  })();
  document.addEventListener('DOMContentLoaded', () => {
    const colour = (element, property) => getComputedStyle(element)[property];
    const mark = document.getElementById('launch-mark').getBoundingClientRect();
    window.splash = {html: colour(document.documentElement, 'backgroundColor'), body: colour(document.body, 'backgroundColor'),
      mark: colour(document.getElementById('launch-mark'), 'color'), notice: colour(document.getElementById('launch-notice'), 'color'),
      box: {left: mark.left, top: mark.top, width: mark.width, height: mark.height}};
  });`;
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Fetch.enable', {patterns: [{urlPattern: '*_bg.wasm'}]});
  for (const scenario of scenarios) {
    const {identifier} = await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: seed(scenario)});
    await cdp.call('Emulation.setEmulatedMedia', {features: [{name: 'prefers-color-scheme', value: scenario.system}]});
    held = undefined;
    await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
    await waitFor('window.splash && document.getElementById("launch")', 'the splash never appeared');
    while (!held) await sleep(20);
    await cdp.call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
    const expected = tokens[scenario.theme];
    const splash = await cdp.evaluate('window.splash');
    assert.deepEqual([splash.html, splash.body].map(channels), [expected.background, expected.background], `${scenario.name}: html and body backgrounds`);
    assert.deepEqual(channels(splash.mark), expected.mark, `${scenario.name}: icon colour`);
    assert.deepEqual(channels(splash.notice), expected.notice, `${scenario.name}: message colour`);
    const before = await pixels(await shot(), splash.box);
    assert.deepEqual(before.background, expected.background, `${scenario.name}: splash pixel`);
    await cdp.call('Fetch.continueRequest', {requestId: held});
    await waitFor('document.querySelector("canvas.ctk-content") && window.presents.get(document.querySelector("canvas.ctk-content")) > 0', 'the UI never presented');
    await waitFor('document.getElementById("launch") === null', `${scenario.name}: the splash never handed over to the app`);
    await waitFor('window.frames.filter(frame => !frame.splash).length >= 3', `${scenario.name}: no frame followed the hand-over`);
    const frames = await cdp.evaluate('window.frames');
    assert.ok(frames.some(frame => frame.splash && !frame.app), `${scenario.name}: the splash showed before the app`);
    assert.ok(frames.some(frame => !frame.splash && frame.app), `${scenario.name}: the app showed after the splash`);
    assert.equal(frames.filter(frame => !frame.splash && !frame.app).length, 0, `${scenario.name}: a frame showed neither the splash nor the app`);
    await cdp.evaluate(`document.documentElement.style.background = document.body.style.background = '#ff00ff'`);
    let after = await pixels(await shot(), splash.box);
    for (let attempt = 0; attempt < 100 && ['255,0,255', '0,0,0'].includes(after.background.join()); attempt++) after = await pixels(await shot(), splash.box);
    assert.ok(!['255,0,255', '0,0,0'].includes(after.background.join()), `${scenario.name}: the launch cover painted`);
    assert.deepEqual(after.background, before.background, `${scenario.name}: cover background matches the splash`);
    assert.ok(after.ink.every((value, index) => Math.abs(value - before.ink[index]) <= 1), `${scenario.name}: cover icon ${after.ink} matches the splash icon ${before.ink}`);
    assert.equal(luminance(after.background) > 0.5, luminance(before.background) > 0.5, `${scenario.name}: the hand-off keeps the luminance`);
    assert.equal(luminance(after.ink) > luminance(after.background), luminance(before.ink) > luminance(before.background), `${scenario.name}: the icon keeps its contrast`);
    await waitFor(`localStorage.getItem('${hintKey}') === '${scenario.theme}'`, `${scenario.name}: the app never remembered the ${scenario.theme} theme`);
    assert.deepEqual(cdp.errors, [], scenario.name);
  }
  console.log(`Splash smoke: ${scenarios.length} cases show the cover's colours before the app starts and the app remembers its theme`);
} finally {
  await cdp.close();
  server.close();
}
