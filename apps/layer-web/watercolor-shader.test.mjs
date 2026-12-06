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
    'const PITCH: i32 = 66;',
    await readFile(join(src, 'paper_sample.wgsl'), 'utf8'),
    await readFile(join(src, 'selection_clip.wgsl'), 'utf8'),
    await readFile(join(src, 'native_tiles', 'color_mode.wgsl'), 'utf8'),
    await readFile(join(src, 'watercolor', 'sim.wgsl'), 'utf8'),
  ];
  return parts.map(part => `${part}\n`).join('');
}

test('composed watercolor sim.wgsl and coarse.wgsl compile cleanly in Chrome WebGPU', async () => {
  const code = await composeWatercolorShader();
  const coarseCode = await readFile(join(src, 'watercolor', 'coarse.wgsl'), 'utf8');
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
          ['fill_paper', {}],
          ['links', {}],
          ['topo_update', {}],
          ['clear_topo_dirty', {}],
          ['flux_lbm', {}],
          ['settle', {}],
          ['reduce_activity', {}],
          ['grow', {}],
          ['select_dab_groups', {}],
          ['sample_start_wet', {}],
          ['dab_bins', {}],
          ['dab_fields', {}],
          ['dab_rel_max', {}],
          ['dab_patch_rel_max', {}],
          ['dab_belly_demand', {}],
          ['dab_belly_demand', {CELL_MIDPOINT: 1}],
          ['dab_belly_budget', {}],
          ['inject', {}],
          ['inject', {CELL_MIDPOINT: 1}],
          ['dab_tip_budget', {}],
          ['dab_tip', {}],
          ['dab_sync', {}],
          ['dab_commit_brush', {}],
          ['settle_brush', {}],
          ['dab_ridge', {}],
          ['publish_contact', {}],
          ['shear_fwd', {}],
          ['shear_mc', {}],
          ['shear_sum_tiles', {}],
          ['shear_scales', {}],
          ['shear_apply', {}],
          ['bead_samples', {}],
          ['bead_solve', {}],
          ['bead_weights', {}],
          ['bead_bisect', {}],
          ['bead_apply', {}],
          ['bead_debit', {}],
          ['reach_h', {}],
          ['reach_v', {}],
          ['clear_reach_dirty', {}],
          ['bake_prep', {}],
          ['bake_sample', {}],
          ['border_values', {}],
          ['halo_values', {}],
          ['border_words', {}],
          ['halo_words', {}],
          ['border_links', {}],
          ['halo_links', {}],
          ['border_scalar', {}],
          ['halo_scalar', {}],
          ['clear_hold', {}],
        ];
        for (const [entryPoint, constants] of specs) {
          await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint, constants}});
          pipelines.push(entryPoint);
        }
      }
      const coarseModule = device.createShaderModule({label: 'watercolor coarse', code: ${JSON.stringify(coarseCode)}});
      const coarseInfo = await coarseModule.getCompilationInfo();
      const coarseErrors = coarseInfo.messages.filter(m => m.type === 'error').map(m => ({type: m.type, lineNum: m.lineNum, linePos: m.linePos, message: m.message}));
      const coarsePipelines = [];
      if (coarseErrors.length === 0) {
        const coarseEntries = [
          'coarse_zero_stats', 'coarse_restrict', 'coarse_blur_force', 'coarse_apply_forces',
          'coarse_advect_friction', 'coarse_vort', 'coarse_confine', 'coarse_visc', 'coarse_div',
          'coarse_jacobi', 'coarse_project', 'coarse_tea_grad',
          'carry_prep', 'carry_mf_b1', 'carry_disp', 'carry_fwd_fast', 'carry_fwd_hw',
          'carry_mc_fast', 'carry_mc_hw', 'carry_sum_tiles', 'carry_scales',
          'carry_apply_full', 'carry_reduce_act',
        ];
        for (const entryPoint of coarseEntries) {
          await device.createComputePipelineAsync({layout: 'auto', compute: {module: coarseModule, entryPoint}});
          coarsePipelines.push(entryPoint);
        }
      }
      device.destroy();
      return {messages, errors, pipelines, coarseErrors, coarsePipelines};
    })()`);
    assert.deepEqual(result.errors, [], JSON.stringify(result.errors, null, 2));
    assert.equal(result.pipelines.length, 51);
    assert.deepEqual(result.coarseErrors, [], JSON.stringify(result.coarseErrors, null, 2));
    assert.equal(result.coarsePipelines.length, 23);
  } finally {
    await cdp.close();
    server.close();
  }
});
