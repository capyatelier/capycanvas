import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome, prepareWorkers} from '../../../tools/cdp.mjs';
import {control, pressAt} from './page.mjs';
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
  let refused = null;
  const refusal = prepareWorkers(cdp, session => cdp.call('Runtime.evaluate', {expression: `if (globalThis.FileSystemSyncAccessHandle) {
    const refused = ${JSON.stringify(refused)}, folders = FileSystemDirectoryHandle.prototype, files = FileSystemFileHandle.prototype, opened = FileSystemSyncAccessHandle.prototype;
    const inside = path => refused && path.startsWith('capy-session-store/' + refused.path), refuse = () => { throw new DOMException('Refused by the test', 'NoModificationAllowedError'); };
    const {createSyncAccessHandle} = files, {write} = opened;
    let published = false, heads = 0;
    files.createSyncAccessHandle = async function() { return Object.assign(await createSyncAccessHandle.call(this), {path: this.path}); };
    opened.write = function(...data) {
      if (published && inside(this.path) && this.path.includes('/head.') && ++heads === refused.head) refuse();
      return write.apply(this, data);
    };
    for (const method of ['getDirectoryHandle', 'getFileHandle']) {
      const open = folders[method];
      folders[method] = async function(name, options) {
        const path = [this.path, name].filter(Boolean).join('/');
        if (inside(path) && !refused.head && (options?.create || !refused.writes)) refuse();
        published ||= inside(path) && options?.create && path.includes('/generations/');
        return Object.assign(await open.call(this, name, options), {path});
      };
    }
  }`}, session));
  await refusal.start();
  await navigate('/seed.html');
  const released = `(() => { ${writer.replace(/^export /gm, '')}; return createRestartStore(); })()`;
  const sources = await cdp.evaluate(`(async () => {
    const store = ${released};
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
  const adopted = keys => `sessionStoreFixture.windows().then(windows => {
    const listing = windows.filter(({manifest}) => manifest?.drawings.some(drawing => ${drawings}.includes(drawing.key)));
    if (listing.length !== 1) return false;
    const [{manifest}] = listing;
    return manifest.restoring.length === 0 && manifest.blocked.length === 0 && ${keys}.every(key => manifest.drawings.some(drawing => drawing.key === key && drawing.id !== 1024 && drawing.id !== 2048))
      && manifest.drawings.some(drawing => String(drawing.id) === String(manifest.active));
  }, () => false)`;
  await until(adopted(drawings), 'one tab adopts both closed windows and restores their drawings');
  const windowsHeld = count => until(`navigator.locks.query().then(({held}) => new Set(held.filter(lock => lock.name.startsWith('capy-session-store:windows/')).map(lock => lock.clientId)).size === ${count})`, `${count} tabs hold a window`);
  const startEnded = count => until(`navigator.locks.query().then(({held, pending}) => ![...held, ...pending].some(({name}) => name === 'capy-session-store:.away')
    && held.filter(({name}) => name.startsWith('capy-session-store:windows/')).length === ${count})`, `${count} tabs have ended their start`);
  const openTab = async () => {
    const {targetId} = await cdp.call('Target.createTarget', {url: 'about:blank'}, null);
    const session = (await cdp.call('Target.attachToTarget', {targetId, flatten: true}, null)).sessionId;
    await cdp.call('Runtime.enable', {}, session);
    await cdp.call('Target.setAutoAttach', {autoAttach: true, waitForDebuggerOnStart: true, flatten: true, filter: [{type: 'worker'}, {exclude: true}]}, session);
    await cdp.call('Page.navigate', {url: origin + '/'}, session);
    for (let waited = 0; ; waited += 250) {
      const {result} = await cdp.call('Runtime.evaluate', {expression: launched, returnByValue: true}, session);
      if (result.value) break;
      assert.ok(waited < 90000, 'another tab never started');
      await new Promise(resolve => setTimeout(resolve, 250));
    }
    await cdp.call('Page.bringToFront');
    return targetId;
  };
  const relaunch = async () => {
    await navigate('/');
    await until(`${launched} && !!document.querySelector('.ctk-a11y [role=button]')`, 'relaunch');
    await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
    await installSessionStoreFixture(cdp.evaluate);
    await until(`!!document.querySelector('.ctk-a11y :is([role=region], [aria-label="Drawing canvas"]):not([aria-busy=true])')`, 'the relaunch settles');
  };
  const restores = async (keys, step) => {
    const generation = await until(`sessionStoreFixture.windows().then(windows => Math.max(...windows.map(({manifest}) => manifest?.generation ?? 0)), () => false)`,
      'the live tab\'s listing is read');
    await relaunch();
    await until(`sessionStoreFixture.windows().then(windows => windows.some(({manifest}) => manifest?.generation > ${generation}), () => false)`, 'the relaunch claims the listed window');
    await until(adopted(keys), step);
  };
  const stored = `Promise.all([sessionStoreFixture.windows(), ...${drawings}.map(async key => [key, await sessionStoreFixture.files(key), await sessionStoreFixture.index('drawings/' + key)])]).then(([windows, ...copies]) => copies.map(([key, files, head]) => {
    const listed = windows.some(({manifest}) => manifest?.drawings.some(drawing => drawing.key === key));
    return [listed && 'listed', head?.mark?.kind, Object.keys(files).join() === '.retired' ? 'swept' : 'kept'].filter(Boolean).join(' ');
  }).sort().join())`;
  const reaches = async (expected, step) => {
    await until(`${stored}.then(value => value === '${expected}', () => false)`, step, 30000).catch(() => {});
    assert.equal(await cdp.evaluate(stored), expected, step);
  };
  const press = async (...controls) => {
    for (const pattern of controls) await pressAt(cdp, await until(control(pattern), `the canvas offers ${pattern}`));
  };
  const second = await openTab();
  await new Promise(resolve => setTimeout(resolve, 5000));
  await until(adopted(drawings), 'a second tab adopts nothing from the live tab');
  await cdp.call('Target.closeTarget', {targetId: second}, null);
  await restores(drawings, 'both drawings are restored again after a relaunch');

  for (const type of ['rawKeyDown', 'keyUp']) await cdp.call('Input.dispatchKeyEvent', {type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27});
  await press(/^Photo$/, /^Close Upgrade drawing/);
  await reaches('listed kept,saved kept', 'a saved drawing closes without a question and keeps its undo');
  const [open] = await cdp.evaluate(`sessionStoreFixture.windows().then(windows => windows.flatMap(({manifest}) => manifest?.drawings ?? []).map(drawing => drawing.key))`);
  await restores(JSON.stringify([open]), 'the drawing left open is restored');
  await reaches('listed kept,saved kept', 'the closed drawing stays closed');

  const others = [await openTab(), await openTab()];
  await windowsHeld(3);
  await cdp.evaluate(`Promise.all([navigator.locks.query(), sessionStoreFixture.windows()]).then(([{held}, windows]) => Promise.all(held.map(({name}) => name.replace('capy-session-store:', ''))
    .filter(path => path.startsWith('windows/') && !windows.some(({key}) => path === 'windows/' + key))
    .map(path => sessionStoreFixture.publish(path, {generation: 1, drawings: [], active: 0, clean_exit: false, restoring: [], blocked: []}))))`);
  await press(/^Undo/);
  await until(control(/^• Upgrade drawing/), 'undoing a step makes the saved drawing unsaved');
  await press(/^File$/, /^Close$/, /^Discard Changes$/);
  await reaches('discarded kept,saved kept', 'an unsaved drawing asks, and its discarded work goes to Recently deleted');
  await navigate('/seed.html');
  for (const targetId of others) await cdp.call('Target.closeTarget', {targetId}, null);
  await windowsHeld(0);
  await relaunch();
  await startEnded(1);
  await reaches('discarded kept,saved kept', 'the next start keeps the work of both closed drawings');
  assert.deepEqual(await cdp.evaluate(`sessionStoreFixture.index('imports').then(index => ${JSON.stringify(sources)}.map(key => index.current.metadata.records[key].drawing))`),
    records.map(record => record.drawing), 'and imports neither of them again');
  assert.deepEqual(await cdp.evaluate(`${released}.list()`), [...sources].sort(), 'the released recovery copies are still there');

  const only = keys => ({generation: 90, drawings: keys.map((key, index) => ({id: index + 1, key})), active: keys.length && 1, clean_exit: false, restoring: [], blocked: []});
  const stores = async (step, written) => {
    console.log(step);
    await navigate('/seed.html');
    await windowsHeld(0);
    await installSessionStoreFixture(cdp.evaluate);
    await cdp.evaluate(`(async () => { for (const [path, value] of Object.entries(${JSON.stringify({windows: null, '.away': null, ...written})})) await sessionStoreFixture[value ? 'publish' : 'remove'](path, value); })()`);
  };
  await stores('A new copy of both drawings', {imports: null, drawings: null});
  await relaunch();
  await startEnded(1);
  const {records: imported} = await cdp.evaluate(`sessionStoreFixture.index('imports').then(index => index.current.metadata)`);
  const [kept, moved] = sources.map(source => imported[source].drawing), source = sources[1];
  const ledger = record => ({records: {...imported, [source]: {...imported[source], ...record}}, windows: {}, unreadable: []});
  const unfinished = ledger({complete: false, baseline: null}), changed = ledger({source: {...imported[source].source, generation: 1}});
  const away = {entries: [{id: '0'.repeat(31) + '1', store: {window: null, key: moved}, state: 'unsaved'}]};
  const [one, two] = ['windows/one', 'windows/two'];
  const listed = async (expected, step) => {
    const lists = `sessionStoreFixture.windows().then(windows => windows.map(({manifest}) => (manifest?.drawings ?? []).map(({key}) => ({'${kept}': 'kept', '${moved}': 'moved'})[key] ?? 'new').sort().join('+')).filter(Boolean).sort().join(' | '), String)`;
    await until(`${lists}.then(value => value === '${expected}')`, step, 20000).catch(() => {});
    assert.equal(await cdp.evaluate(lists), expected, step);
  };
  const told = path => `[...document.querySelectorAll('.ctk-a11y *')].some(node => [node.getAttribute('aria-label'), node.textContent].join().includes('Recovery unavailable: ${path}'))`;
  const owned = keys => cdp.evaluate(`navigator.locks.query().then(({held}) => held.some(({name}) => ${JSON.stringify(keys.map(key => 'capy-session-store:' + key))}.includes(name)))`);
  const complete = `sessionStoreFixture.index('imports').then(index => index.current.metadata.records['${source}'].complete && index.current.metadata.records['${source}'].drawing === '${moved}', () => false)`;
  const starts = async (expected, step, check = () => {}) => {
    await navigate('/seed.html');
    await windowsHeld(0);
    const [other] = await Promise.all([openTab(), relaunch()]);
    await startEnded(2);
    await listed(expected, step);
    await check();
    await cdp.call('Target.closeTarget', {targetId: other}, null);
  };
  const version = () => cdp.evaluate(`sessionStoreFixture.snapshot('${moved}').then(({current}) => current.id)`);
  const again = ledger({...changed.records[source], baseline: await version()});
  const both = {[one]: only([kept, moved]), imports: ledger({})}, alone = {...both, [one]: only([kept])}, uncopied = {[`drawings/${moved}`]: null};
  const run = async cases => { for (const [step, written, expected] of cases) {
    await stores(step, written);
    await starts(expected, `${step}: two tabs that start together list each drawing once`);
  } };
  await run([
    ['A merge that stopped before the second list was emptied', {...both, [two]: only([moved])}, 'kept+moved'],
    ['A drawing that waits for an answer', {...both, [one]: {...only([kept, moved]), blocked: [2]}}, 'kept+moved'],
    ['A row whose import was never recorded', {...both, [one]: only([kept, moved, 'never-recorded'])}, 'kept+moved'],
    ['An import whose copy got ahead of its record', {...both, imports: unfinished}, 'kept+moved+new'],
    ['A drawing the old app saved again while it waits for an answer', {...both, [one]: {...only([kept, moved]), blocked: [2]}, imports: again}, 'kept+moved+new'],
    ['A drawing the old app saved again after its restore was interrupted', {...both, [one]: {...only([kept, moved]), restoring: [{id: 2, generation: 90}]}, imports: again}, 'kept+moved+new'],
  ]);
  assert.equal(await version(), again.records[source].baseline, 'neither writes to the copy');
  await run([
    ['A drawing the old app saved again', {...both, imports: again}, 'kept+moved'],
    ['A drawing that was put away', {...alone, '.away': away}, 'kept'],
    ['A drawing that was put away before the old app saved it again', {...alone, '.away': away, imports: changed}, 'kept+new'],
    ['A finished import whose copy is damaged', {...both, [`drawings/${moved}/generations`]: null}, 'kept+moved'],
    ['An unfinished import without a copy', {...both, ...uncopied, imports: unfinished}, 'kept+moved'],
  ]);
  await until(complete, 'the unfinished import is finished under its own key');

  await stores('A list that cannot be emptied', {...both, [two]: only([moved])});
  await cdp.evaluate(`sessionStoreFixture.copy('${moved}', 'closed').then(() => sessionStoreFixture.write('drawings/closed/.retiring', 'retiring'))`);
  const closed = `sessionStoreFixture.files('closed').then(files => Object.keys(files).join() === '.retired' ? 'swept' : 'kept')`;
  refused = {path: two, writes: true};
  await starts('kept+moved | moved', 'no tab adopts a drawing that another list still names', async () => {
    assert.equal(await owned([one, two]), false, 'no tab keeps a part of the batch');
    await until(told(two + ': '), 'the painter is told which list stopped it');
  });
  assert.equal(await cdp.evaluate(closed), 'kept', 'a start that adopts nothing sweeps nothing');
  refused = null;
  await starts('kept+moved', 'the next start adopts the whole batch');
  await navigate('/seed.html');
  await windowsHeld(0);
  await relaunch();
  await until(`${closed}.then(value => value === 'swept')`, 'a start without another tab sweeps the closed drawing');

  await stores('An import record that cannot be read', {...both, ...uncopied, imports: unfinished});
  refused = {path: 'imports'};
  await starts('kept+moved', 'a drawing that may still be imported keeps its row');
  refused = null;
  await starts('kept+moved', 'the next start finishes the import');
  await until(complete, 'the interrupted import is finished under its own key');

  await stores('An import whose record is refused after it became visible', {[one]: only([kept]), imports: {...ledger({}), records: {[sources[0]]: imported[sources[0]]}}});
  refused = {path: 'imports', head: 2};
  await relaunch();
  await until(`sessionStoreFixture.index('imports').then(index => index.current.metadata.records['${source}']?.complete, () => false)`, 'the restore finishes the import');
  refused = null;
  await starts('kept+new', 'the next start still has the drawing');
  await starts('kept+new', 'and so has the one after it');

  const {targetId: holder} = await cdp.call('Target.createTarget', {url: origin + '/seed.html'}, null);
  const {sessionId: holding} = await cdp.call('Target.attachToTarget', {targetId: holder, flatten: true}, null);
  const hold = (names, time) => cdp.call('Runtime.evaluate', {awaitPromise: true, expression: `new Promise(held => {
    const locks = ${JSON.stringify(names)}, next = () => locks.length ? navigator.locks.request(locks.shift(), next) : (held(), new Promise(resolve => ${time} && setTimeout(resolve, ${time})));
    next();
  })`}, holding);
  const freed = () => cdp.call('Page.navigate', {url: origin + '/seed.html'}, holding);
  await stores('Another tab sweeps', both);
  await hold(['capy-session-store:.away', `capy-session-store:${one}`], 2500);
  await relaunch();
  await startEnded(1);
  assert.equal(await owned([one]), true, 'a start waits for the sweep and gets its window');
  await stores('Another tab hangs in an import', both);
  await hold(['capy-session-store:imports'], 0);
  await relaunch();
  await until(`navigator.locks.query().then(({held}) => ${JSON.stringify([kept, moved])}.every(key => held.some(({name}) => name === 'capy-session-store:drawings/' + key)))`, 'both drawings are restored without the import record');
  await freed();
  await stores('Another tab hangs with the lists', both);
  await hold(['capy-session-store:.away'], 0);
  await relaunch();
  await windowsHeld(1);
  assert.equal(await owned([one]), false, 'a start that waited too long opens a new window');
  assert.equal(await cdp.evaluate(told('')), false, 'without a message, because the other tab has the drawings');
  await listed('kept+moved', 'and leaves the saved list alone');
  await freed();

  const damaged = async (step, written) => {
    await stores(step, {imports: ledger({}), ...written});
    await cdp.evaluate(`Promise.all(['head.0', 'head.1'].map(head => sessionStoreFixture.write('${two}/' + head, new Uint8Array(2048))))`);
  };
  const files = () => cdp.evaluate(`(async () => {
    let folder = await navigator.storage.getDirectory();
    for (const name of ['capy-session-store', 'windows', 'two']) folder = await folder.getDirectoryHandle(name);
    const names = [];
    for await (const [name, {kind}] of folder.entries()) if (kind === 'file') names.push(name);
    return names.sort().join();
  })()`);
  await damaged('A damaged list after a close that failed', {[one]: only([moved]), [two]: only([kept, 'lost']), '.away': {entries: [{...away.entries[0], store: {window: null, key: 'resting'}}]}});
  await cdp.evaluate(`(async () => {
    const drawings = await (await (await navigator.storage.getDirectory()).getDirectoryHandle('capy-session-store')).getDirectoryHandle('drawings');
    for (const key of await Array.fromAsync(drawings.keys())) if (!['${kept}', '${moved}'].includes(key)) await drawings.removeEntry(key, {recursive: true});
    for (const key of ['lost', 'resting', 'gone']) await sessionStoreFixture.copy('${moved}', key);
    await sessionStoreFixture.write('drawings/gone/.retired', 'retired');
    await sessionStoreFixture.write('drawings/${kept}/.retiring', 'retiring');
  })()`);
  const generations = () => cdp.evaluate(`Promise.all(['${kept}', '${moved}', 'lost', 'resting'].map(key => sessionStoreFixture.snapshot(key).then(({current}) => current.id))).then(ids => ids.join())`);
  const saved = await generations();
  await hold([`capy-session-store:${one}`], 0);
  await relaunch();
  await windowsHeld(2);
  await listed('moved', 'nothing more is offered while another tab is open');
  assert.match(await files(), /\.damaged/, 'its list may name the drawings');
  await freed();
  for (const [refuse, offered] of [[{path: '.away/head'}, 'moved'], [{path: `${one}/generations`, writes: true}, 'moved'], [{path: `drawings/${kept}`}, 'moved+new']]) {
    refused = refuse;
    await starts(offered, `only drawings that can be read and listed are offered while ${refused.path} is refused`);
    assert.match(await files(), /\.damaged/, 'the damaged list goes on protecting every drawing');
  }
  refused = null;
  await relaunch();
  for (const waiting of [1, 0]) {
    await pressAt(cdp, await until(control(/^Retry$/), 'a drawing nobody names waits for an answer'));
    await until(`sessionStoreFixture.index('${one}').then(({current: {metadata}}) => metadata.blocked.length + metadata.restoring.length === ${waiting}, () => false)`, 'it is restored');
  }
  await until(`/A list of drawings from an earlier session could not be read/.test(document.querySelector('.ctk-a11y').outerHTML)`, 'the painter is told about the damaged list');
  await listed('kept+moved+new', 'no drawing that was closed or put away comes back');
  assert.doesNotMatch(await files(), /\.damaged/, 'the damaged list is gone');
  assert.equal(await generations(), saved, 'every drawing keeps its last edit and undo');
  await starts('kept+moved+new', 'all stay listed after a restart');
  assert.equal(await generations(), saved, 'and nothing was swept');

  const filler = Array.from({length: 1024}, (_, index) => 'filler-' + index);
  await damaged('A damaged list beside a full one', {[one]: {...only(filler), blocked: filler.map((_, index) => index + 1)}, [two]: only([kept, moved])});
  await relaunch();
  await startEnded(1);
  assert.match(await files(), /\.damaged/, 'a list that would be too long leaves the damaged one in place');

  await stores('An imported drawing without a copy while the old app holds its source', {...both, ...uncopied});
  await hold([`capy-session:drawing:${source}`], 0);
  await starts('kept+moved', 'the drawing keeps its row until its source can be read');
  await freed();
  await starts('kept+new', 'the next start imports it again');
  await run([
    ['A discarded drawing whose copy is missing', {...alone, ...uncopied}, 'kept'],
    ['A discarded import that never finished', {...alone, ...uncopied, imports: unfinished}, 'kept'],
  ]);
  await cdp.call('Target.closeTarget', {targetId: holder}, null);
  await refusal.check();
  assert.deepEqual(cdp.errors, []);
  console.log('Recovery smoke: one tab adopts two closed windows of released 1.0.15 recovery copies, a second tab adopts nothing, both drawings restore again after a relaunch, a saved drawing closes with its undo, an unsaved one asks and its discarded work is kept, neither comes back, and starts that were interrupted, refused, held up or run together never lose a drawing or list it twice');
} finally {
  await cdp.close();
  server.close();
}
