import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';
import {packageWeb, writeWorker} from '../package.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const released = process.argv.includes('--prebuilt') ? join(root, 'dist/capycanvas') : packageWeb();
assert.ok(existsSync(join(released, '.capy-package')), 'Build the package first');
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const fixture = mkdtempSync(join(target, 'package-smoke-'));
const release1 = join(fixture, 'release1');
const release2 = join(fixture, 'release2');
cpSync(released, release1, {recursive: true});
cpSync(released, release2, {recursive: true});

const findHashedAsset = (dir, prefix, ext) => {
  const match = readdirSync(join(dir, 'assets')).find(name => new RegExp(`^${prefix}\\.[0-9a-f]{20}\\${ext}$`).test(name));
  assert.ok(match, `missing hashed asset ${prefix}.<hash>${ext}`);
  return `assets/${match}`;
};

const addPackagedFiles = (dir, additions, extraStartJs = '') => {
  const oldManifestRel = findHashedAsset(dir, 'packaged-files', '.json');
  const manifest = JSON.parse(readFileSync(join(dir, oldManifestRel), 'utf8'));
  const relPaths = [];
  mkdirSync(join(dir, 'packaged'), {recursive: true});
  for (const [logicalName, bytes] of additions) {
    const hash = createHash('sha256').update(bytes).digest('hex');
    const relPath = `packaged/${hash}${extname(logicalName).toLowerCase()}`;
    writeFileSync(join(dir, relPath), bytes);
    manifest.files[logicalName] = {path: relPath, size: bytes.length, sha256: hash};
    relPaths.push(relPath);
  }
  const manifestData = JSON.stringify(manifest, null, 2) + '\n';
  const newManifestName = `packaged-files.${createHash('sha256').update(manifestData).digest('hex').slice(0, 20)}.json`;
  const newManifestRel = `assets/${newManifestName}`;
  writeFileSync(join(dir, newManifestRel), manifestData);
  if (newManifestRel !== oldManifestRel) rmSync(join(dir, oldManifestRel));

  const html = readFileSync(join(dir, 'index.html'), 'utf8');
  const oldStartRel = html.match(/assets\/start\.[0-9a-f]{20}\.js/)[0];
  const oldManifestBase = oldManifestRel.slice('assets/'.length);
  const startSource = readFileSync(join(dir, oldStartRel), 'utf8').replaceAll(oldManifestBase, newManifestName) + extraStartJs;
  const newStartRel = `assets/start.${createHash('sha256').update(startSource).digest('hex').slice(0, 20)}.js`;
  writeFileSync(join(dir, newStartRel), startSource);
  if (newStartRel !== oldStartRel) rmSync(join(dir, oldStartRel));
  writeFileSync(join(dir, 'index.html'), html.replaceAll(oldStartRel, newStartRel));
  writeWorker(dir);
  return {relPaths, manifest};
};

const sharedBytes = Buffer.from('shared-packaged-file-across-two-releases\n');
const v1Bytes = Buffer.from('release-1-only-packaged-file\n');
const v2Bytes = Buffer.from('release-2-only-packaged-file\n');
const r1 = addPackagedFiles(release1, [['test/shared.bin', sharedBytes], ['test/only-v1.bin', v1Bytes]]);
const [sharedPath, v1Path] = r1.relPaths;
const r2 = addPackagedFiles(
  release2,
  [['test/shared.bin', sharedBytes], ['test/only-v2.bin', v2Bytes]],
  '\nglobalThis.capyTestRelease = "updated";',
);
const [, v2Path] = r2.relPaths;
const creditsPath = r1.manifest.files['credits.json'].path;

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json',
  '.webmanifest': 'application/manifest+json', '.png': 'image/png', '.md': 'text/plain', '.bin': 'application/octet-stream'};
const state = {online: true, site: release1, hits: new Map()};
const server = createServer((request, response) => {
  if (!state.online) return request.socket.destroy();
  const pathname = decodeURIComponent(new URL(request.url, 'http://localhost').pathname).replace(/^\/$/, '/index.html');
  state.hits.set(pathname, (state.hits.get(pathname) || 0) + 1);
  const path = join(state.site, pathname);
  try {
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream', 'cache-control': 'no-cache'}).end(readFileSync(path));
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});
const started = async step => {
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.reload', {ignoreCache: false});
  await loaded;
  await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
    if (!document.getElementById('launch') && document.querySelector('canvas.ctk-content')) resolve();
    else if (performance.now() - start > 90000) reject(Error(${JSON.stringify(step)} + ': the app never started: ' + document.getElementById('launch-notice')?.textContent));
    else setTimeout(poll, 50); })(); })`);
  return cdp.evaluate(`(async () => ({controlled: !!navigator.serviceWorker.controller, release: globalThis.capyTestRelease ?? 'released',
    caches: (await caches.keys()).filter(key => key.startsWith('capycanvas:')).length}))()`);
};
const until = async (expression, step) => {
  for (let waited = 0; waited < 60000; waited += 250) {
    if (await cdp.evaluate(expression)) return;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.fail(`${step}: ${expression} never held`);
};
const packagedCachePaths = () => cdp.evaluate(`(async () => {
  const keys = (await caches.keys()).filter(k => k.startsWith('capycanvas-packaged:'));
  if (!keys.length) return [];
  const cache = await caches.open(keys[0]);
  return (await cache.keys()).map(req => new URL(req.url).pathname.replace(/^\\//, '')).sort();
})()`);
const fetchText = relPath => cdp.evaluate(`fetch(${JSON.stringify('./' + relPath)}).then(async r => ({ok: r.ok, status: r.status, text: await r.text()}))`);

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until('navigator.serviceWorker.ready.then(() => true)', 'install');
  let now = await started('first controlled launch');
  assert.deepEqual(now, {controlled: true, release: 'released', caches: 1}, 'the package worker controls the app and precaches it');
  await until(`(async () => {
    const keys = (await caches.keys()).filter(k => k.startsWith('capycanvas-packaged:'));
    if (!keys.length) return false;
    const cache = await caches.open(keys[0]);
    const paths = (await cache.keys()).map(req => new URL(req.url).pathname);
    return paths.includes(${JSON.stringify('/' + creditsPath)})
      && paths.includes(${JSON.stringify('/' + sharedPath)})
      && paths.includes(${JSON.stringify('/' + v1Path)});
  })()`, 'release 1 background packaged prefetch');

  state.online = false;
  now = await started('offline launch');
  assert.equal(now.release, 'released', 'the precached release starts offline');
  assert.equal((await fetchText(sharedPath)).text, sharedBytes.toString('utf8'), 'shared packaged file serves offline in release 1');
  assert.equal((await fetchText(v1Path)).text, v1Bytes.toString('utf8'), 'release 1 packaged file serves offline');
  assert.ok(JSON.parse((await fetchText(creditsPath)).text).schema === 1, 'credits.json serves offline in release 1');

  state.online = true;
  state.site = release2;
  state.hits.clear();
  now = await started('update launch');
  assert.equal(now.release, 'updated', 'a new release at the same ./sw.js reaches open installs on the next launch');
  const version = readFileSync(join(release2, '.capy-package'), 'utf8').trim();
  await until(`(async () => (await caches.keys()).some(key => key.endsWith(':${version}'))
    && (({installing, waiting}) => !installing && !waiting)(await navigator.serviceWorker.getRegistration()))()`, 'update activation');
  await until(`(async () => {
    const keys = (await caches.keys()).filter(k => k.startsWith('capycanvas-packaged:'));
    if (!keys.length) return false;
    const cache = await caches.open(keys[0]);
    const paths = (await cache.keys()).map(req => new URL(req.url).pathname);
    return paths.includes(${JSON.stringify('/' + v2Path)});
  })()`, 'release 2 background packaged prefetch');
  assert.equal(state.hits.get('/' + sharedPath) || 0, 0, 'unchanged content-hashed packaged file must not be re-fetched on update');
  assert.ok((state.hits.get('/' + v2Path) || 0) >= 1, 'new packaged file must be fetched on update');

  state.online = false;
  await cdp.call('Page.navigate', {url: 'about:blank'});
  const coldLoaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await coldLoaded;
  await cdp.evaluate(`new Promise((resolve, reject) => { const start = performance.now(); (function poll() {
    if (!document.getElementById('launch') && document.querySelector('canvas.ctk-content')) resolve();
    else if (performance.now() - start > 90000) reject(Error('offline cold launch after update: app never started'));
    else setTimeout(poll, 50); })(); })`);
  now = await cdp.evaluate(`(async () => ({controlled: !!navigator.serviceWorker.controller, release: globalThis.capyTestRelease ?? 'released',
    caches: (await caches.keys()).filter(key => key.startsWith('capycanvas:')).length}))()`);
  assert.equal(now.release, 'updated', 'the updated release is what starts offline');
  assert.equal((await fetchText(sharedPath)).text, sharedBytes.toString('utf8'), 'shared packaged file stays available offline after update');
  assert.equal((await fetchText(v2Path)).text, v2Bytes.toString('utf8'), 'new release 2 packaged file serves offline');
  await until(`(async () => {
    const keys = (await caches.keys()).filter(k => k.startsWith('capycanvas-packaged:'));
    if (!keys.length) return false;
    const cache = await caches.open(keys[0]);
    const paths = (await cache.keys()).map(req => new URL(req.url).pathname);
    return !paths.includes(${JSON.stringify('/' + v1Path)});
  })()`, 'obsolete release 1 packaged hash pruned when release 1 cache is dropped');
  const finalPaths = await packagedCachePaths();
  assert.ok(finalPaths.includes(sharedPath) && finalPaths.includes(v2Path) && finalPaths.includes(creditsPath) && !finalPaths.includes(v1Path),
    `unexpected packaged cache contents after release 2 offline reload: ${finalPaths.join(', ')}`);

  assert.deepEqual(cdp.errors, []);
  console.log('Package smoke: the packaged app starts, runs offline from its worker, updates in place through ./sw.js, keeps unchanged packaged hashes without refetch, and prunes unused packaged hashes');
} finally {
  await cdp.close();
  server.close();
  rmSync(fixture, {recursive: true, force: true});
}
