import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {installSessionStoreFixture} from './session-store-fixture.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const site = process.argv.find(arg => arg.startsWith('--site='))?.slice(7) || join(target, 'recovery-smoke');
if (!process.argv.some(arg => arg.startsWith('--site='))) execFileSync('bash', ['apps/layer-web-gpu/build.sh', site, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const fixture = new URL('../../../crates/layer-core/src/package/codec/fixtures/v1.0.14-paint-session/', import.meta.url);
const head = JSON.parse(await readFile(new URL('head.json', fixture), 'utf8'));
const current = await readFile(new URL(`generations/${head.current.id}.json`, fixture), 'utf8');
const previous = await readFile(new URL(`generations/${head.previous.id}.json`, fixture), 'utf8');
const digest = value => createHash('sha256').update(value).digest('hex');
assert.equal(digest(current), head.current.sha256);
assert.equal(digest(previous), head.previous.sha256);
const records = [JSON.parse(previous), JSON.parse(current)];
const resourceIds = [...new Set(records.flatMap(record => record.resources.map(resource => resource.id)))];
const resources = await Promise.all(resourceIds.map(async id => ({id, bytes: Array.from(await readFile(new URL(`resources/${id}.bin`, fixture)))})));
const writer = await readFile(new URL('../../../crates/layer-host/tests/compat/1.0.15/web/restart-store.js', import.meta.url), 'utf8');

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const pathname = new URL(request.url, 'http://localhost').pathname;
  if (pathname === '/seed.html') return response.writeHead(200, {'content-type': 'text/html'}).end('<!doctype html><title>Released web session</title>');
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
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const navigate = async path => {
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: origin + path});
  await loaded;
};
const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 250) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.fail(`${step}: ${expression} never held`);
};
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await navigate('/seed.html');
  const sources = await cdp.evaluate(`(async () => {
    const store = (() => { ${writer.replace(/^export /gm, '')}; return createRestartStore(); })();
    const payloads = ${JSON.stringify(resources)}.flatMap(({id, bytes}) => { const data = new Uint8Array(bytes), blocks = [];
      for (let offset = 0; offset < data.length; offset += 4 * 1024 * 1024) blocks.push({id: id + '-' + offset / (4 * 1024 * 1024), bytes: data.slice(offset, offset + 4 * 1024 * 1024)});
      return blocks; });
    const ids = payloads.map(payload => payload.id), keys = [];
    for (const id of [1024, 2048]) {
      const key = 'released-import-' + crypto.randomUUID(), window = 'released-window-' + crypto.randomUUID();
      await store.publish(key, {generation: 1, resources: ids, metadata: ${JSON.stringify(previous)}}, payloads);
      await store.publish(key, {generation: 2, resources: ids, metadata: ${JSON.stringify(current)}}, [], [], 1);
      await store.publishManifest(window, {generation: 1, drawings: [{id, key}], active: id, clean_exit: false, restoring: [], blocked: []});
      keys.push(key);
    }
    return keys;
  })()`);
  const launched = `!document.getElementById('launch') && !!document.querySelector('canvas.ctk-content')`;
  await navigate('/');
  await until(launched, 'launch');
  await installSessionStoreFixture(cdp.evaluate);
  await until(`sessionStoreFixture.index('imports').then(index => ${JSON.stringify(sources)}.every(key => index?.current.metadata.records[key]?.complete === true), () => false)`,
    'both closed windows\' released recovery copies are imported');
  const records = await cdp.evaluate(`sessionStoreFixture.index('imports').then(index => ${JSON.stringify(sources)}.map(key => index.current.metadata.records[key]))`);
  for (const [index, record] of records.entries()) assert.deepEqual(record.source, {key: sources[index], generation: 2, sha256: digest(current)});
  const drawings = JSON.stringify(records.map(record => record.drawing));
  const adopted = `sessionStoreFixture.windows().then(windows => {
    const listing = windows.filter(({manifest}) => manifest?.drawings.some(drawing => ${drawings}.includes(drawing.key)));
    if (listing.length !== 1) return false;
    const [{manifest}] = listing;
    return manifest.restoring.length === 0 && manifest.blocked.length === 0 && ${drawings}.every(key => manifest.drawings.some(drawing => drawing.key === key && drawing.id !== 1024 && drawing.id !== 2048))
      && manifest.drawings.some(drawing => String(drawing.id) === String(manifest.active));
  }, () => false)`;
  await until(adopted, 'one tab adopts both closed windows and restores their drawings');
  const {targetId} = await cdp.call('Target.createTarget', {url: origin + '/'}, null);
  const second = (await cdp.call('Target.attachToTarget', {targetId, flatten: true}, null)).sessionId;
  await cdp.call('Runtime.enable', {}, second);
  for (let waited = 0; ; waited += 250) {
    const {result} = await cdp.call('Runtime.evaluate', {expression: launched, returnByValue: true}, second);
    if (result.value) break;
    assert.ok(waited < 90000, 'the second tab never started');
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  await new Promise(resolve => setTimeout(resolve, 5000));
  await until(adopted, 'a second tab adopts nothing from the live tab');
  await cdp.call('Target.closeTarget', {targetId}, null);
  const generation = await until(`sessionStoreFixture.windows().then(windows => Math.max(...windows.map(({manifest}) => manifest?.generation ?? 0)), () => false)`,
    'the live tab\'s listing is read');
  await navigate('/');
  await until(launched, 'relaunch');
  await installSessionStoreFixture(cdp.evaluate);
  await until(`sessionStoreFixture.windows().then(windows => windows.some(({manifest}) => manifest?.generation > ${generation}), () => false)`, 'the relaunch claims the listed window');
  await until(adopted, 'both drawings are restored again after a relaunch');
  assert.deepEqual(cdp.errors, []);
  console.log('Recovery smoke: one tab adopts two closed windows of released 1.0.15 recovery copies, a second tab adopts nothing, and both drawings restore again after a relaunch');
} finally {
  await cdp.close();
  server.close();
}
