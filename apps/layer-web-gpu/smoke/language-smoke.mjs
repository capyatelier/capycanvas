import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(target, 'language-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const message = (tag, key) => readFileSync(join(root, 'assets/locales', tag, 'settings.ftl'), 'utf8').match(new RegExp(`^${key} = (.+)$`, 'm'))[1];
const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  let body;
  try { body = await readFile(path); } catch { return response.writeHead(404).end(); }
  response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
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
const element = (role, label) => `[...document.querySelectorAll('.ctk-a11y [role=${role}]')].find(node => node.getAttribute('aria-label') === ${JSON.stringify(label)})`;
const shown = async (role, label) => {
  for (let waited = 0; waited < 10000; waited += 50) {
    if (await cdp.evaluate(`!!${element(role, label)}`)) return;
    await sleep(50);
  }
  assert.fail(`no ${role} labelled ${label}`);
};
const press = async (role, label) => {
  await shown(role, label);
  await cdp.evaluate(`${element(role, label)}.click()`);
};
const choose = async (from, tag, endonym) => {
  await press('combobox', message(from, 'settings-language'));
  await press('menuitemradio', endonym);
  await shown('dialog', message(tag, 'settings-title'));
};
const labelInk = async names => {
  const rows = await cdp.evaluate(`${JSON.stringify(names)}.map(name => {
    const box = [...document.querySelectorAll('.ctk-a11y [role=menuitemradio]')].find(node => node.getAttribute('aria-label') === name).getBoundingClientRect();
    return [box.left, box.top, box.width, box.height].map(Math.round); })`);
  const png = (await cdp.call('Page.captureScreenshot', {format: 'png'})).data;
  return cdp.evaluate(`(async () => {
    const image = new Image();
    image.src = 'data:image/png;base64,${png}';
    await image.decode();
    const context = new OffscreenCanvas(image.width, image.height).getContext('2d', {willReadFrequently: true});
    context.drawImage(image, 0, 0);
    return ${JSON.stringify(rows)}.map(([x, y, width, height]) => {
      const data = context.getImageData(x, y, width, height).data;
      return Array.from({length: width * height}, (_, index) => [0, 1, 2].reduce((sum, channel) => sum + Math.abs(data[index * 4 + channel] - data[channel]), 0) > 96 ? 1 : 0).join('');
    });
  })()`);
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
    if (document.querySelector('.ctk-a11y [role=button]')) resolve();
    else if (performance.now() - start > 90000) reject(Error('the UI never mounted its accessibility tree')); else setTimeout(poll, 50); })(); })`);
  await sleep(2000);
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus()`);
  await press('button', 'New drawing');
  await press('button', 'Create');
  while (!await cdp.evaluate(`!!document.querySelector('.ctk-a11y [aria-label="Drawing canvas"]:not([aria-busy="true"])')`)) await sleep(50);
  await press('button', 'Settings');
  await shown('dialog', message('en', 'settings-title'));
  await press('combobox', message('en', 'settings-language'));
  await shown('menuitemradio', '日本語');
  await sleep(500);
  const [japanese, korean, simplified, traditional, thai] = await labelInk(['日本語', '한국어', '简体中文', '繁體中文', 'ไทย']);
  for (const [name, ink] of [['日本語', japanese], ['한국어', korean], ['简体中文', simplified], ['ไทย', thai]]) assert.ok(ink.includes('1'), `${name} draws no ink`);
  assert.notEqual(japanese, korean, '日本語 and 한국어 draw the same boxes');
  assert.notEqual(simplified, traditional, '简体中文 and 繁體中文 draw the same boxes');
  assert.notEqual(japanese, thai, '日本語 and ไทย draw the same boxes');
  await press('menuitemradio', '日本語');
  await shown('dialog', message('ja', 'settings-title'));
  await choose('ja', 'th', 'ไทย');
  await choose('th', 'en', 'English');
  assert.deepEqual(cdp.errors, []);
  console.log('Language smoke: the Language menu draws every endonym; Japanese, Thai and English replace the UI text without a reload');
} finally {
  await cdp.close();
  server.close();
}
