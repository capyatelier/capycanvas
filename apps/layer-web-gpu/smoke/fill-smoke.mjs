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
const out = prebuilt || join(process.env.CARGO_TARGET_DIR || join(root, 'target'), 'fill-smoke');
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
  '--ozone-platform=wayland', '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const mouse = (type, x, y, buttons = 0) => cdp.call('Input.dispatchMouseEvent', {type, x, y, button: type === 'mouseMoved' && !buttons ? 'none' : 'left', buttons, clickCount: 1});
const drag = async (...points) => {
  await mouse('mouseMoved', ...points[0]);
  await sleep(100);
  await mouse('mousePressed', ...points[0], 1);
  for (const point of points.slice(1)) { await sleep(40); await mouse('mouseMoved', ...point, 1); }
  await sleep(60);
  await mouse('mouseReleased', ...points.at(-1));
};
const key = async (name, code, modifiers = 0) => {
  for (const type of ['rawKeyDown', 'keyUp']) await cdp.call('Input.dispatchKeyEvent', {type, key: name, code, windowsVirtualKeyCode: name.toUpperCase().charCodeAt(0), modifiers});
};
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 50) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(50);
  }
  assert.fail(`${step}: ${expression} never held`);
};
const control = pattern => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => ${pattern}.test(element.getAttribute('aria-label')));
  if (!found) return null;
  const {x, y, width, height} = found.getBoundingClientRect();
  return width > 0 && {at: [x + width / 2, y + height / 2]};
})()`;
const color = async (x, y) => {
  const {data} = await cdp.call('Page.captureScreenshot', {format: 'png', clip: {x, y, width: 1, height: 1, scale: 1}});
  return data;
};
const press = async (pattern, step) => { await drag((await until(control(pattern), step)).at); await sleep(700); };
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await until(`!document.getElementById('launch') && Boolean(document.querySelector('.ctk-a11y [role=button]'))`, 'the app starts');
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await sleep(300);
  while (!await cdp.evaluate(control(/^Create$/))) await press(/^New(?: drawing)?$/, 'the gallery offers New');
  await press(/^Create$/, 'New opens the New drawing dialog');
  await until(control(/^Drawing canvas$/), 'New opens a canvas');
  await sleep(1500);
  await press(/^Pen \(P\)/, 'the Pen is in the toolbar');
  const [x, y] = (await until(control(/^Drawing canvas$/), 'the canvas has a place')).at;
  await drag([x - 120, y - 80], [x + 120, y - 80], [x + 120, y + 80], [x - 120, y + 80], [x - 120, y - 80]);
  await sleep(1500);
  await press(/^Fill .*\(F\)/, 'Fill is in the toolbar');
  const took = [];
  for (const [fillX, limit] of [[x, 15000], [x + 200, 4000], [x, 4000], [x + 200, 4000]]) {
    const beside = [fillX - 12, y + 24], before = await color(...beside);
    await drag([fillX, y]);
    const start = performance.now();
    while (await color(...beside) === before) assert.ok(performance.now() - start < limit, `fill ${took.length + 1} appears while the pointer stays still`);
    took.push(Math.round(performance.now() - start));
    await key('z', 'KeyZ', 2);
    await sleep(1500);
  }
  assert.deepEqual(cdp.errors, []);
  console.log(`Fill smoke: with the pointer still, fills appeared after ${took.join(', ')} ms`);
} finally {
  await cdp.close();
  server.close();
}
