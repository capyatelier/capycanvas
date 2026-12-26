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
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'gallery-open-smoke');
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

let frames = null;
const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
  if (event.method === 'Page.screencastFrame') {
    frames?.push(event.params.data);
    cdp.call('Page.screencastFrameAck', {sessionId: event.params.sessionId}).catch(() => {});
  }
}});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(100);
  }
  assert.fail(`${step}: ${expression} never held`);
};
const control = (pattern, role) => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element =>
    ${pattern}.test(element.getAttribute('aria-label')) && element.getBoundingClientRect().width > 0 && (!${JSON.stringify(role)} || element.getAttribute('role') === ${JSON.stringify(role)}));
  if (!found) return null;
  const box = found.getBoundingClientRect();
  return [box.x + box.width / 2, box.y + box.height / 2];
})()`;
const mouse = params => cdp.call('Input.dispatchMouseEvent', params);
const press = async ([x, y]) => {
  await mouse({type: 'mouseMoved', x, y});
  await mouse({type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1});
  await sleep(60);
  await mouse({type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1});
};
const departures = recorded => cdp.evaluate(`(async () => {
  const pixels = await Promise.all(${JSON.stringify(recorded)}.map(async data => {
    const image = new Image();
    image.src = 'data:image/png;base64,' + data;
    await image.decode();
    const [x, y, width, height] = [image.width / 6, image.height / 6, image.width * 2 / 3, image.height * 2 / 3].map(Math.round);
    const context = new OffscreenCanvas(width, height).getContext('2d', {willReadFrequently: true});
    context.drawImage(image, x, y, width, height, 0, 0, width, height);
    return context.getImageData(0, 0, width, height).data;
  }));
  const last = pixels.at(-1);
  return pixels.map(data => { let sum = 0; for (let i = 0; i < data.length; i += 4) sum += Math.abs(data[i] - last[i]) + Math.abs(data[i + 1] - last[i + 1]) + Math.abs(data[i + 2] - last[i + 2]); return sum / (data.length / 4 * 3); });
})()`);
const canvasSettled = `Boolean(document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]:not([aria-busy="true"])'))`;
const gallerySettled = `!document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]') && Boolean(document.querySelector('.ctk-a11y [role="grid"]:not([aria-busy="true"])'))`;
const settledFrames = () => cdp.evaluate(`new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))`);
const open = async name => {
  const tile = await until(control(/Still life/, 'gridcell'), 'the gallery shows Still life');
  await mouse({type: 'mouseMoved', x: tile[0], y: tile[1]});
  frames = [];
  await cdp.call('Page.startScreencast', {format: 'png', everyNthFrame: 1, maxWidth: 1400, maxHeight: 900});
  await settledFrames();
  await press(tile);
  await until(canvasSettled, `${name}: canvas settles after opening`);
  await settledFrames();
  await cdp.call('Page.stopScreencast');
  const recorded = frames;
  frames = null;
  const distance = await departures(recorded);
  const landed = distance.findIndex(value => value < 2.5);
  assert.ok(landed >= 0, `${name}: the preview never landed on the drawing`);
  const worst = Math.max(...distance.slice(landed));
  assert.ok(worst < 6, `${name}: the hand-over departs ${worst.toFixed(1)} levels from the canvas after the preview lands (${distance.map(value => value.toFixed(1)).join(' ')})`);
  return worst;
};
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
  await until(`${gallerySettled} && Boolean(${control(/Still life/, 'gridcell')})`, 'a fresh gallery fills with the starter drawings');
  const cold = await open('cold open');
  await press(await until(control(/^Gallery(?:$|[ …(])/), 'the canvas offers Gallery'));
  await until(`${gallerySettled} && Boolean(${control(/Still life/, 'gridcell')})`, 'returning to the gallery settles');
  const warm = await open('warm open');
  assert.deepEqual(cdp.errors, []);
  console.log(`Gallery open smoke: Still life lands and dissolves into its canvas within ${Math.max(cold, warm).toFixed(1)} levels, cold and warm`);
} finally {
  await cdp.close();
  server.close();
}
