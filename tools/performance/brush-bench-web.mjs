import {execFileSync} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {dirname, extname, resolve, sep} from 'node:path';
import {parseArgs} from 'node:util';
import {chromeGpuStatus, connectTab, launchChrome} from '../cdp.mjs';

const {values: options} = parseArgs({options: {
  site: {type: 'string'}, plan: {type: 'string'}, output: {type: 'string'},
  timeout: {type: 'string'}, adb: {type: 'string'}, photo: {type: 'string'},
}});
const plan = JSON.parse(await readFile(options.plan, 'utf8'));
const timeout = Number(options.timeout);
const site = resolve(options.site);
const files = ['meta.json', 'frames.csv', 'samples.csv', 'events.jsonl', 'done.json'];
const types = {
  '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm',
  '.json': 'application/json', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png',
  '.webmanifest': 'application/manifest+json',
};
const server = createServer(async (request, response) => {
  try {
    const pathname = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
    if (pathname === '/bench-fixture.jpg' && options.photo) {
      const body = await readFile(options.photo);
      response.writeHead(200, {'content-type': 'image/jpeg', 'cache-control': 'no-store'}).end(body);
      return;
    }
    const file = resolve(site, '.' + (pathname === '/' ? '/index.html' : pathname));
    if (!file.startsWith(site + sep)) {
      response.writeHead(403).end();
      return;
    }
    const body = await readFile(file);
    response.writeHead(200, {
      'content-type': types[extname(file)] || 'application/octet-stream',
      'cache-control': 'no-store',
      'cross-origin-opener-policy': 'same-origin',
      'cross-origin-embedder-policy': 'require-corp',
    }).end(body);
  } catch {
    response.writeHead(404).end();
  }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const port = server.address().port;
const origin = `http://127.0.0.1:${port}`;
const url = `${origin}/?capy-bench=${randomUUID()}`;
if (options.photo) plan.document.path = origin + '/bench-fixture.jpg';
await writeFile(resolve(dirname(options.output), 'effective-plan.json'), JSON.stringify(plan));
const cdpOptions = {timeout: method => method === 'Runtime.evaluate' ? timeout : 30000};
const adb = (...args) => execFileSync(options.adb, args, {encoding: 'utf8'}).trim();

let cdp, forwarded, reversed, tabId;
try {
  if (options.adb) {
    if (!process.env.ANDROID_SERIAL) throw Error('Reserve Android and launch through devices.py run');
    adb('reverse', '--no-rebind', `tcp:${port}`, `tcp:${port}`);
    reversed = true;
    forwarded = adb('forward', 'tcp:0', 'localabstract:chrome_devtools_remote');
    const endpoint = `http://127.0.0.1:${forwarded}`;
    adb('shell', 'am', 'start', '-a', 'android.intent.action.VIEW', '-d', url, '-p', 'com.android.chrome');
    cdp = await connectTab(endpoint, tab => {
      if (tab.type !== 'page' || tab.url !== url) return false;
      tabId = tab.id;
      return true;
    }, cdpOptions);
  } else {
    cdp = await launchChrome(['--enable-gpu', '--enable-unsafe-webgpu'], cdpOptions);
    await cdp.attachPage();
    await cdp.call('Page.enable');
    const loaded = cdp.once('Page.loadEventFired', 120000);
    await cdp.call('Page.navigate', {url});
    await loaded;
  }
  await cdp.call('Runtime.enable');
  const ready = await cdp.evaluate(`new Promise((resolve, reject) => {
    const deadline = performance.now() + 120000;
    const wait = () => {
      if (typeof window.capyBench === 'function') resolve(true);
      else if (document.getElementById('launch')?.hasAttribute('data-failed')) reject(Error('Application startup failed: ' + document.getElementById('launch-notice')?.textContent));
      else if (performance.now() > deadline) reject(Error('capyBench is unavailable'));
      else setTimeout(wait, 100);
    };
    wait();
  })`);
  if (!ready) throw Error('Bench page is unavailable');
  const lengths = await cdp.evaluate(`(async () => {
    const result = await window.capyBench(${JSON.stringify(JSON.stringify(plan))});
    if (result.error !== undefined) throw Error('capyBench refused the plan: ' + result.error);
    const output = {};
    for (const file of ${JSON.stringify(files)}) {
      if (typeof result.files?.[file] !== 'string') throw Error('capyBench did not return ' + file);
      output[file] = result.files[file];
    }
    window.__capyBrushBenchResults = output;
    return Object.fromEntries(Object.entries(output).map(([name, text]) => [name, text.length]));
  })()`);
  await mkdir(options.output, {recursive: true});
  for (const file of files) {
    const chunks = [];
    const key = JSON.stringify(file);
    for (let offset = 0; offset < lengths[file]; offset += 524288) {
      chunks.push(await cdp.evaluate(`window.__capyBrushBenchResults[${key}].slice(${offset}, ${offset + 524288})`));
    }
    await writeFile(resolve(options.output, file), chunks.join(''));
  }
  await cdp.evaluate('delete window.__capyBrushBenchResults');
} catch (error) {
  if (cdp && !options.adb && process.platform === 'linux') {
    await chromeGpuStatus(cdp).then(status => console.error('chrome://gpu ' + status))
      .catch(error => console.error('chrome://gpu: ' + error.message));
  }
  throw error;
} finally {
  await cdp?.close();
  if (forwarded) {
    if (tabId) {
      await fetch(`http://127.0.0.1:${forwarded}/json/close/${tabId}`).catch(() => {});
    }
    adb('forward', '--remove', `tcp:${forwarded}`);
  }
  if (reversed) adb('reverse', '--remove', `tcp:${port}`);
  server.close();
}
