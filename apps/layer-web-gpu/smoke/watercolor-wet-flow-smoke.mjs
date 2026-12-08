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
const prebuilt = process.argv.find(argument => argument.startsWith('--site='))?.slice('--site='.length);
const out = prebuilt || join(target, 'watercolor-wet-flow-smoke');
if (!prebuilt) execFileSync('bash', ['apps/layer-web-gpu/build.sh', out, 'dev-perf'], {cwd: root, stdio: 'inherit'});

const types = {'.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.webmanifest': 'application/manifest+json'};
const server = createServer(async (request, response) => {
  const path = join(out, new URL(request.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html'));
  try {
    const body = await readFile(path);
    response.writeHead(200, {'content-type': types[extname(path)] || 'application/octet-stream'}).end(body);
  } catch { response.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await once(server, 'listening');

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const cdp = await launchChrome([
  '--enable-gpu', '--enable-unsafe-webgpu', '--window-size=1400,900',
  ...(process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface'] : []),
], {timeout: 120000, onEvent: event => {
  if (event.method === 'Runtime.consoleAPICalled' && event.params.type === 'error')
    cdp.report(event.params.args.map(arg => arg.value || arg.description).join(' '));
}});

const until = async (expression, step, timeout = 90000) => {
  for (let waited = 0; waited < timeout; waited += 100) {
    const value = await cdp.evaluate(expression);
    if (value) return value;
    await sleep(100);
  }
  throw new Error(`timeout: ${step}`);
};

const runMovingLift = async (label, {cpuRate, startX, startY, endX, endY, dt, upOffsetMs, holdMs, maxGapLimitMs}) => {
  await cdp.call('Emulation.setCPUThrottlingRate', {rate: cpuRate});
  await sleep(150);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: startX, y: startY, pointerType: 'mouse'});
  await sleep(50);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mousePressed', x: startX, y: startY, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
  const steps = 14;
  for (let i = 1; i <= steps; i++) {
    const t = i / steps;
    const x = startX + (endX - startX) * t;
    const y = startY + (endY - startY) * t + Math.sin(t * Math.PI * 2) * 16;
    await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x, y, button: 'left', buttons: 1, pointerType: 'mouse'});
    await sleep(dt);
  }
  if (upOffsetMs > 0) await sleep(upOffsetMs);
  await cdp.evaluate(`window.__wcFlow.reset()`);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseReleased', x: endX + 18, y: endY + 6, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
  await sleep(holdMs);
  const report = await cdp.evaluate(`window.__wcFlow.report()`);
  assert.ok(
    report.washCount >= 30,
    `${label}: watercolor wash did not keep flowing without cursor input (${JSON.stringify(report)})`,
  );
  assert.ok(
    report.presentCount >= 30,
    `${label}: canvas stopped presenting while water flowed (${JSON.stringify(report)})`,
  );
  assert.ok(
    report.maxWashGapMs < maxGapLimitMs,
    `${label}: watercolor flow froze for ${report.maxWashGapMs} ms without cursor input (${JSON.stringify(report)})`,
  );
  assert.deepEqual(
    report.firedLongTimers,
    [],
    `${label}: active flow stalled until a long fallback timer fired (${JSON.stringify(report)})`,
  );
  return report;
};

try {
  await cdp.attachPage();
  await cdp.call('Runtime.enable');
  await cdp.call('Page.enable');
  await cdp.call('Emulation.setFocusEmulationEnabled', {enabled: true});
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', {source: `(() => {
    const state = {t0: 0, washTimes: [], presentTimes: [], firedLongTimers: []};
    const origSetTimeout = window.setTimeout.bind(window);
    window.setTimeout = (cb, delay, ...args) => {
      const ms = Number(delay);
      if (state.t0 > 0 && ms >= 300) {
        const armed = state.t0;
        return origSetTimeout((...a) => {
          if (state.t0 === armed) {
            state.firedLongTimers.push({t: Math.round(performance.now() - state.t0), delay: Math.round(ms)});
          }
          return typeof cb === 'function' ? cb(...a) : undefined;
        }, delay, ...args);
      }
      return origSetTimeout(cb, delay, ...args);
    };
    const origPresent = GPUCanvasContext.prototype.getCurrentTexture;
    GPUCanvasContext.prototype.getCurrentTexture = function () {
      if (state.t0 > 0 && this.canvas?.classList?.contains('ctk-content')) {
        state.presentTimes.push(performance.now() - state.t0);
      }
      return origPresent.call(this);
    };
    const origCompute = GPUCommandEncoder.prototype.beginComputePass;
    GPUCommandEncoder.prototype.beginComputePass = function (desc) {
      if (state.t0 > 0 && desc?.label === 'watercolor wash') {
        state.washTimes.push(performance.now() - state.t0);
      }
      return origCompute.call(this, desc);
    };
    window.__wcFlow = {
      reset() {
        state.t0 = performance.now();
        state.washTimes.length = 0;
        state.presentTimes.length = 0;
        state.firedLongTimers.length = 0;
      },
      report() {
        const end = performance.now() - state.t0;
        let maxWashGapMs = 0;
        let prev = 0;
        for (const t of state.washTimes) {
          maxWashGapMs = Math.max(maxWashGapMs, t - prev);
          prev = t;
        }
        maxWashGapMs = Math.max(maxWashGapMs, end - prev);
        const result = {
          washCount: state.washTimes.length,
          presentCount: state.presentTimes.length,
          maxWashGapMs: Math.round(maxWashGapMs),
          firedLongTimers: state.firedLongTimers.slice(),
        };
        state.t0 = 0;
        return result;
      },
    };
  })();`});
  const loaded = cdp.once('Page.loadEventFired', 60000);
  await cdp.call('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/`});
  await loaded;
  await until(`!document.getElementById('launch') && !!document.querySelector('.ctk-a11y [role=button]')`, 'launch');
  await sleep(1000);
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]')?.focus()`);
  await until(`!!document.querySelector('.ctk-a11y [aria-label="Tool Set"]')`, 'a11y tree');
  await sleep(250);
  const selected = await cdp.evaluate(`(() => {
    const btn = [...document.querySelectorAll('.ctk-a11y [role=button][aria-label]')].find(el => el.getAttribute('aria-label')?.startsWith('Watercolor'));
    if (!btn) return false;
    btn.click();
    return true;
  })()`);
  assert.ok(selected, 'Watercolor tool button is available');
  await sleep(500);

  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: 450, y: 240, pointerType: 'mouse'});
  await cdp.call('Input.dispatchMouseEvent', {type: 'mousePressed', x: 450, y: 240, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse'});
  await sleep(30);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseMoved', x: 480, y: 240, button: 'left', buttons: 1, pointerType: 'mouse'});
  await sleep(30);
  await cdp.call('Input.dispatchMouseEvent', {type: 'mouseReleased', x: 480, y: 240, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse'});
  await sleep(2500);

  const results = [];
  for (const [label, opts] of [
    ['1x-fast-a', {cpuRate: 1, startX: 440, startY: 280, endX: 880, endY: 320, dt: 8, upOffsetMs: 0, holdMs: 1400, maxGapLimitMs: 350}],
    ['1x-fast-b', {cpuRate: 1, startX: 440, startY: 360, endX: 880, endY: 400, dt: 10, upOffsetMs: 4, holdMs: 1400, maxGapLimitMs: 350}],
    ['3x-moving-a', {cpuRate: 3, startX: 440, startY: 440, endX: 880, endY: 480, dt: 10, upOffsetMs: 0, holdMs: 2600, maxGapLimitMs: 450}],
    ['3x-moving-b', {cpuRate: 3, startX: 440, startY: 520, endX: 880, endY: 560, dt: 12, upOffsetMs: 4, holdMs: 2600, maxGapLimitMs: 450}],
  ]) {
    results.push([label, await runMovingLift(label, opts)]);
  }
  await cdp.call('Emulation.setCPUThrottlingRate', {rate: 1});
  assert.deepEqual(cdp.errors, []);
  console.log(`Watercolor wet-flow smoke: ${results.map(([l, r]) => `${l}=${JSON.stringify(r)}`).join(' ')}`);
} finally {
  await cdp.close();
  server.close();
}
