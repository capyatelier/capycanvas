import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {test} from 'node:test';
import {fileURLToPath} from 'node:url';
import {dirname, join} from 'node:path';
import {launchChrome} from '../../tools/cdp.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const src = join(root, 'crates', 'layer-render-wgpu', 'src');

async function composeWatercolorShader() {
  const parts = [
    'const PITCH: i32 = 66;\nconst COARSE_PITCH: i32 = 18;',
    await readFile(join(src, 'paper_sample.wgsl'), 'utf8'),
    await readFile(join(src, 'selection_clip.wgsl'), 'utf8'),
    await readFile(join(src, 'native_tiles', 'color_mode.wgsl'), 'utf8'),
    await readFile(join(src, 'watercolor', 'sim.wgsl'), 'utf8'),
  ];
  return parts.map(part => `${part}\n`).join('');
}

test('composed watercolor sim.wgsl compiles cleanly in Chrome WebGPU', async () => {
  const code = await composeWatercolorShader();
  const server = createServer((req, res) => {
    res.writeHead(200, {'content-type': 'text/html'});
    res.end('<!doctype html><title>wc-wgsl</title>');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const {port} = server.address();
  const cdp = await launchChrome([
    '--headless=new',
    '--ozone-platform=headless',
    '--enable-gpu',
    '--enable-unsafe-webgpu',
    ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
  ]);
  try {
    await cdp.attachPage();
    await cdp.call('Page.enable');
    const loaded = cdp.once('Page.loadEventFired');
    await cdp.call('Page.navigate', {url: `http://127.0.0.1:${port}/`});
    await loaded;
    const result = await cdp.evaluate(`(async () => {
      if (!navigator.gpu) throw Error('WebGPU unavailable');
      const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'}) || await navigator.gpu.requestAdapter();
      if (!adapter) throw Error('WebGPU adapter unavailable');
      const device = await adapter.requestDevice();
      const code = ${JSON.stringify(code)};
      const module = device.createShaderModule({label: 'watercolor sim', code});
      const info = await module.getCompilationInfo();
      const messages = info.messages.map(m => ({type: m.type, lineNum: m.lineNum, linePos: m.linePos, message: m.message}));
      const errors = messages.filter(m => m.type === 'error');
      const pipelines = [];
      if (errors.length === 0) {
        const specs = [
          ['step', {STEP_X: 8, STEP_Y: 8}],
          ['step', {STEP_X: 16, STEP_Y: 16}],
          ['grow', {}],
          ['reach_h', {}],
          ['reach_v', {}],
          ['clear_reach_dirty', {}],
          ['bake', {}],
          ['inject', {}],
          ['spare', {}],
        ];
        for (const [entryPoint, constants] of specs) {
          await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint, constants}});
          pipelines.push(entryPoint);
        }
      }
      device.destroy();
      return {messages, errors, pipelines};
    })()`);
    assert.deepEqual(result.errors, [], JSON.stringify(result.errors, null, 2));
    assert.equal(result.pipelines.length, 9);
  } finally {
    await cdp.close();
    server.close();
  }
});
