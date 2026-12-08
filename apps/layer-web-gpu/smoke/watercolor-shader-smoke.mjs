import assert from 'node:assert/strict';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchChrome} from '../../../tools/cdp.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const shaderRoot = join(root, 'crates/layer-render-wgpu/src');
const parts = await Promise.all([
  readFile(join(shaderRoot, 'paper_sample.wgsl'), 'utf8'),
  readFile(join(shaderRoot, 'selection_clip.wgsl'), 'utf8'),
  readFile(join(shaderRoot, 'native_tiles/color_mode.wgsl'), 'utf8'),
  readFile(join(shaderRoot, 'watercolor/sim.wgsl'), 'utf8'),
  readFile(join(shaderRoot, 'watercolor/ribbon.wgsl'), 'utf8'),
]);
const coarseSource = await readFile(join(shaderRoot, 'watercolor/coarse.wgsl'), 'utf8');
const compactCarrySource = await readFile(join(shaderRoot, 'watercolor/coarse_carry_compact.wgsl'), 'utf8');
const pitches = [
  ['4px', 'const CELL_PX: u32 = 4;\nconst SLOT: i32 = 64;\nconst PITCH: i32 = 66;\nconst SUB_PITCH: i32 = 258;\nconst SCALE: f32 = 1.0;'],
  ['8px', 'const CELL_PX: u32 = 8;\nconst SLOT: i32 = 32;\nconst PITCH: i32 = 34;\nconst SUB_PITCH: i32 = 130;\nconst SCALE: f32 = 2.0;'],
];

const server = createServer((_request, response) => {
  response.writeHead(200, {'content-type': 'text/html'}).end('<!doctype html>');
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const cdp = await launchChrome([
  ...(process.argv.includes('--headless') ? ['--headless=new', '--ozone-platform=headless'] : ['--ozone-platform=wayland']),
  '--enable-gpu', '--enable-unsafe-webgpu',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000});
try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  for (const [label, header] of pitches) {
    for (const [name, code] of [
      ['sim+ribbon', `${[header, ...parts].join('\n')}\n`],
      ['coarse', `${header}\n${coarseSource}\n`],
      ['coarse+carry-compact', `${header}\n${coarseSource}\n${compactCarrySource}\n`],
    ]) {
      const messages = await cdp.evaluate(`(async (code) => {
        const adapter = await navigator.gpu.requestAdapter();
        if (!adapter) throw new Error('WebGPU adapter unavailable');
        const device = await adapter.requestDevice();
        const module = device.createShaderModule({code});
        const info = await module.getCompilationInfo();
        device.destroy();
        return info.messages.map(m => ({type: m.type, lineNum: m.lineNum, linePos: m.linePos, message: m.message}));
      })(${JSON.stringify(code)})`);
      const errors = messages.filter(m => m.type === 'error');
      assert.deepEqual(errors, [], `Watercolor ${name} ${label} WGSL failed WebGPU validation:\n${messages.map(m => `${m.type} L${m.lineNum}:${m.linePos} ${m.message}`).join('\n')}`);
      console.log(`Watercolor shader smoke (${name} ${label}): 0 validation errors`);
    }
  }
} finally {
  await cdp.close();
  server.close();
}
