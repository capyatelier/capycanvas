import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = process.env.CARGO_TARGET_DIR || join(root, 'target');
const out = join(target, 'ctk-web-services');
execFileSync('cargo', ['build', '--locked', '--target', 'wasm32-unknown-unknown', '-p', 'ctk-web', '--example', 'services'], {cwd: root, stdio: 'inherit'});
execFileSync(process.env.LAYER_WASM_BINDGEN || 'wasm-bindgen', ['--target', 'web', '--out-dir', out,
  join(target, 'wasm32-unknown-unknown/debug/examples/services.wasm')], {stdio: 'inherit'});
await writeFile(join(out, 'index.html'), `<!doctype html><button id="go" style="width:200px;height:100px">go</button><button id="psd" style="width:200px;height:100px">psd</button>
<script type="module">import init, * as services from './services.js';
delete window.showOpenFilePicker; delete window.showSaveFilePicker;
Object.defineProperty(window, 'launchQueue', {value: {setConsumer(consumer) { window.launch = consumer; }}, configurable: true});
window.services = init().then(() => services);
document.querySelector('#go').addEventListener('click', () => { window.run = window.services.then(s => s.web5_open_and_save('written by the smoke')); });
document.querySelector('#psd').addEventListener('click', () => { window.psdRun = window.services.then(s => s.web_psd_worker_retains_dropped_file(new URL('./services.js', location.href).href)); });</script>`);

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  const body = await readFile(path).catch(() => null);
  if (body) response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  else response.writeHead(404).end();
}).listen(0, '127.0.0.1');
await once(server, 'listening');
const scratch = await mkdtemp(join(tmpdir(), 'ctk-web-services-'));
const opened = join(scratch, 'opened.txt');
await writeFile(opened, 'picked by the smoke');
const psdFile = join(scratch, 'picked.psd');
const psdHeader = Buffer.alloc(32);
psdHeader.write('8BPS', 0, 'ascii');
psdHeader.writeUInt16BE(1, 4);
await writeFile(psdFile, psdHeader);

let chooser;
const cdp = await launchChrome(['--ozone-platform=wayland', '--enable-gpu', '--enable-unsafe-webgpu'], {timeout: 120000, onEvent: event => {
  if (event.method === 'Page.fileChooserOpened') chooser?.(event.params);
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
  if (event.method === 'Runtime.exceptionThrown') cdp.report(event.params.exceptionDetails.exception?.description || event.params.exceptionDetails.text);
}});
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('DOM.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  const origin = `http://127.0.0.1:${server.address().port}`;
  await cdp.call('Browser.grantPermissions', {origin, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite']});
  await cdp.call('Browser.setDownloadBehavior', {behavior: 'allow', downloadPath: scratch});
  await cdp.call('Page.setInterceptFileChooserDialog', {enabled: true});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `${origin}/`});
  await loaded;
  await cdp.evaluate('window.services.then(() => true)');

  const png = [...Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8AAQv8BD/kD/YURmXYAAAAASUVORK5CYII=', 'base64')];
  const [readPng, app] = await cdp.evaluate(`window.services.then(s => s.web5_clipboard_round_trip(new Uint8Array(${JSON.stringify(png)}))).then(([png, app]) => [[...png], app])`);
  const size = bytes => [Buffer.from(bytes.slice(16, 20)).readUInt32BE(), Buffer.from(bytes.slice(20, 24)).readUInt32BE()];
  assert.deepEqual(readPng.slice(0, 8), png.slice(0, 8), 'the clipboard holds a PNG');
  assert.deepEqual(size(readPng), [2, 1], 'the copied PNG reads back with its size');
  assert.equal(app, 'application/x-capycanvas-clip nonce-7', 'the app clip identity reads back from its web custom format');

  const picked = new Promise(resolve => { chooser = resolve; });
  await cdp.call('Runtime.evaluate', {expression: "document.querySelector('#go').click()", userGesture: true});
  const {backendNodeId} = await picked;
  await cdp.call('DOM.setFileInputFiles', {files: [opened], backendNodeId});
  const result = await cdp.evaluate('window.run');
  assert.equal(result, 'saved.txt:picked by the smoke', 'the opened file reads and the save target is named');
  let saved;
  for (let i = 0; i < 50 && saved === undefined; i++) {
    saved = await readFile(join(scratch, 'saved.txt'), 'utf8').catch(() => undefined);
    if (saved === undefined) await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(saved, 'written by the smoke', 'the saved file downloads with the written bytes');
  const launched = await cdp.evaluate(`window.services.then(s => {
    const opened = s.web7_listen_for_launched_files();
    window.launch({files: [{getFile: async () => new File(['launched by the OS'], 'launched.capy')}]});
    return opened;
  })`);
  assert.equal(launched, '1 launched.capy:launched by the OS:true', 'a file the OS launches the app with opens through the launch queue');

  const pickedPsd = new Promise(resolve => { chooser = resolve; });
  await cdp.call('Runtime.evaluate', {expression: "document.querySelector('#psd').click()", userGesture: true});
  const psdChooser = await pickedPsd;
  await cdp.call('DOM.setFileInputFiles', {files: [psdFile], backendNodeId: psdChooser.backendNodeId});
  const psdResult = await cdp.evaluate('window.psdRun');
  assert.equal(psdResult, 'picked.psd:psd-meta:8BPS:32', 'worker file input retains dropped FileHandle and transfers buffers');
  const memoryResult = await cdp.evaluate(`window.services.then(s => s.web_worker_reads_memory_file(new URL('./services.js', location.href).href))`);
  assert.equal(memoryResult, 'memory-meta:8BPS:32', 'a worker file job reads an in-memory file');
  const saveOver = during => cdp.evaluate(`(async () => {
    const folder = await navigator.storage.getDirectory();
    const write = async (file, text) => { const output = await file.createWritable(); await output.write(text); await output.close(); };
    const other = await folder.getFileHandle('picked.txt', {create: true});
    await write(other, 'as it was opened');
    const file = await folder.getFileHandle('picked.txt');
    file.createWritable = async () => {
      const output = await FileSystemFileHandle.prototype.createWritable.call(file);
      await (${during})(output, () => write(other, 'from another app'));
      return output;
    };
    window.showOpenFilePicker = async () => [file];
    try { return [await (await window.services).web_save_over_picked_file('from the canvas'), await (await other.getFile()).text()]; }
    finally { delete window.showOpenFilePicker; }
  })()`);
  assert.deepEqual(await saveOver('() => {}'), ['saved', 'from the canvas'], 'a picked file takes the new bytes');
  assert.deepEqual(await saveOver('(_, changeFile) => changeFile()'), ['The file changed while it was being saved', 'from another app'], 'a file changed while it is written is left alone');
  assert.deepEqual(await saveOver(`output => { output.write = async () => { throw new DOMException('Disk full', 'QuotaExceededError'); }; }`), ['Disk full', 'as it was opened'], 'a failed write keeps the file');

  assert.deepEqual(cdp.errors, []);
  console.log('Services smoke: clipboard PNG and app clip round-trip, an opened file reads, a saved file downloads, a picked file is written only while unchanged, a launched file opens, worker jobs read picked and in-memory files');
} finally {
  await cdp.close();
  server.close();
}
