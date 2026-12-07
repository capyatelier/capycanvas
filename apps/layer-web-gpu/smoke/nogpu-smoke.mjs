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
const out = join(target, 'nogpu-smoke');
execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const icon = (await readFile(join(root, 'assets/icons/layer-zen-looking-up-symbolic.svg'), 'utf8')).match(/ d="([^"]+)"/)[1];
assert.ok((await readFile(join(out, 'index.html'), 'utf8')).includes(` d="${icon}"`), 'the splash draws the app icon');

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const linuxChrome = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36';
const iphone = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1';
const android = 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Mobile Safari/537.36';
const firefox = 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0';
const withoutWebGpu = `Object.defineProperty(Navigator.prototype, 'gpu', {get: () => undefined, configurable: true});`;
const withoutAdapter = `navigator.gpu.requestAdapter = async () => null;`;
const withoutDevice = `GPUAdapter.prototype.requestDevice = () => Promise.reject(new DOMException('No device', 'OperationError'));`;
const cannotCompile = `for (const name of ['instantiateStreaming', 'instantiate']) WebAssembly[name] = () => Promise.reject(new WebAssembly.CompileError('Out of memory compiling the app'));`;
const secure = `http://127.0.0.1:${server.address().port}/`;
const insecure = `http://insecure.test:${server.address().port}/`;
const linuxMessage = 'Google Chrome on Linux doesn’t support WebGPU with Vulkan on your graphics card yet.';
const genericMessage = 'This browser doesn’t support WebGPU yet.';
const scenarios = [
  {name: 'Linux Chrome without WebGPU', userAgent: linuxChrome, platform: 'Linux x86_64', script: withoutWebGpu, url: secure, message: linuxMessage},
  {name: 'Linux Chrome without an adapter', userAgent: linuxChrome, platform: 'Linux x86_64', script: withoutAdapter, url: secure, message: linuxMessage},
  {name: 'Linux Chrome without a device', userAgent: linuxChrome, platform: 'Linux x86_64', script: withoutDevice, url: secure, message: linuxMessage},
  {name: 'iPhone', userAgent: iphone, platform: 'iPhone', script: withoutWebGpu, url: secure, message: 'Update iOS or iPadOS to 26 or later, then reopen this page in Safari.'},
  {name: 'Android', userAgent: android, platform: 'Linux armv81', script: withoutWebGpu, url: secure, message: 'Update Chrome and Android, then reopen this page in Chrome.'},
  {name: 'Firefox on Linux', userAgent: firefox, platform: 'Linux x86_64', script: withoutWebGpu, url: secure, message: genericMessage},
  {name: 'a browser that cannot compile the app', userAgent: linuxChrome, platform: 'Linux x86_64', script: cannotCompile, url: secure,
    message: 'Capy Canvas couldn’t open. Reload the page, and update your browser if it happens again.', uncaught: 'Out of memory compiling the app'},
  {name: 'an insecure address', userAgent: linuxChrome, platform: 'Linux x86_64', script: '', url: insecure, message: 'Open Capy Canvas from a secure https:// link.'},
];
const themes = {dark: {background: 'rgb(51, 51, 51)', mark: 'rgb(250, 250, 251)'}, light: {background: 'rgb(184, 184, 184)', mark: 'rgb(46, 46, 50)'}};

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900', '--host-resolver-rules=MAP insecure.test 127.0.0.1',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const shot = async () => (await cdp.call('Page.captureScreenshot', {format: 'png'})).data;
const hide = (id, hidden) => cdp.evaluate(`document.getElementById('${id}').style.visibility = '${hidden ? 'hidden' : ''}'`);
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  for (const scenario of scenarios) for (const [theme, colors] of Object.entries(themes)) {
    const name = `${scenario.name} in the ${theme} theme`;
    await cdp.call('Emulation.setUserAgentOverride', {userAgent: scenario.userAgent, platform: scenario.platform});
    await cdp.call('Emulation.setEmulatedMedia', {features: [{name: 'prefers-color-scheme', value: theme}]});
    const {identifier} = await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: scenario.script});
    await cdp.call('Page.navigate', {url: scenario.url});
    await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
      if (document.getElementById('launch-notice')?.textContent) resolve();
      else if (performance.now() - start > 60000) reject(Error('no message appeared')); else setTimeout(poll, 50); })(); })`);
    await cdp.call('Page.removeScriptToEvaluateOnNewDocument', {identifier});
    const page = await cdp.evaluate(`(() => {
      const box = id => { const {left, top, width, height} = document.getElementById(id).getBoundingClientRect(); return {left, top, width, height}; };
      const style = id => getComputedStyle(document.getElementById(id));
      return {mark: box('launch-mark'), notice: box('launch-notice'), message: document.getElementById('launch-notice').textContent,
        background: getComputedStyle(document.body).backgroundColor, markColor: style('launch-mark').color,
        visible: style('launch-mark').visibility === 'visible' && style('launch-notice').visibility === 'visible',
        size: [innerWidth, innerHeight]};
    })()`);
    assert.equal(page.message, scenario.message, name);
    assert.equal(page.background, colors.background, `${name}: background`);
    assert.equal(page.markColor, colors.mark, `${name}: icon colour`);
    assert.ok(page.visible && page.mark.width > 0 && page.notice.width > 0, `${name}: icon and message are shown`);
    assert.ok(Math.abs(page.mark.left + page.mark.width / 2 - page.size[0] / 2) < 1 && Math.abs(page.mark.top + page.mark.height / 2 - page.size[1] / 2) < 1, `${name}: icon is centred`);
    assert.ok(page.notice.top > page.mark.top + 0.9 * page.mark.height && page.notice.top + page.notice.height <= page.size[1], `${name}: message is below the icon`);
    const both = await shot();
    await hide('launch-mark', true);
    const withoutMark = await shot();
    await hide('launch-mark', false);
    await hide('launch-notice', true);
    const withoutNotice = await shot();
    await hide('launch-notice', false);
    assert.notEqual(both, withoutMark, `${name}: the icon is painted`);
    assert.notEqual(both, withoutNotice, `${name}: the message is painted`);
    const errors = cdp.errors.splice(0);
    assert.ok(errors.every(error => scenario.uncaught && error.includes(scenario.uncaught)), `${name}: ${errors.join('; ')}`);
    assert.equal(errors.length > 0, Boolean(scenario.uncaught), `${name}: an uncaught failure is logged only when the scenario expects one`);
  }
  console.log(`No-WebGPU smoke: ${scenarios.length} cases in light and dark show the icon with one message below it and log no errors`);
} finally {
  await cdp.close();
  server.close();
}
