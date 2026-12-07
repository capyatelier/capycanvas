import assert from "node:assert/strict";
import test from "node:test";
import {compileFraction, countedWasm, createLaunchProgress, launchSegments, wasmTotal} from "./launch-progress.js";

const segments = {download: 0.5, wasm: 0.75};

function harness() {
  const style = new Map();
  const element = {style: {setProperty: (name, value) => style.set(name, Number(value))}};
  let frames = [], time = 0;
  const progress = createLaunchProgress({
    element, segments, estimateMs: 1000, now: () => time,
    request: (callback) => frames.push(callback),
    cancel: () => { frames = []; },
  });
  const advance = (ms) => {
    time += ms;
    const due = frames;
    frames = [];
    for (const callback of due) callback(time);
  };
  return {progress, advance, shown: () => style.get("--launch-progress")};
}

test("progress rises monotonically through download, compile and finish without passing the wasm segment", () => {
  const {progress, advance, shown} = harness();
  const seen = [shown()];
  for (let bytes = 0; bytes <= 100; bytes += 10) {
    progress.received(bytes, 100);
    advance(16);
    seen.push(shown());
  }
  progress.compiling();
  for (let step = 0; step < 200; step++) {
    advance(16);
    seen.push(shown());
  }
  assert.ok(seen.every((value, index) => index === 0 || value >= seen[index - 1]), `not monotonic: ${seen}`);
  assert.ok(seen.at(-1) > segments.download && seen.at(-1) < segments.wasm);
  progress.finish();
  assert.equal(shown(), segments.wasm);
});

test("a cached load jumps straight into the compile segment and still rises smoothly", () => {
  const {progress, advance, shown} = harness();
  progress.received(100, 100);
  progress.compiling();
  const seen = [];
  for (let step = 0; step < 30; step++) {
    advance(16);
    seen.push(shown());
  }
  assert.ok(seen.every((value, index) => index === 0 || value >= seen[index - 1]));
  assert.ok(seen[0] < segments.download, "the first frame eases in instead of jumping");
  assert.ok(seen.at(-1) >= segments.download);
});

test("a frame timestamp from before the first request never moves the bar back", () => {
  const {progress, advance, shown} = harness();
  progress.received(100, 100);
  progress.compiling();
  advance(-40);
  assert.ok(shown() >= 0);
  const earlier = shown();
  advance(-10);
  assert.ok(shown() >= earlier);
});

test("a late or out-of-order byte count never lowers the bar", () => {
  const {progress, advance, shown} = harness();
  progress.received(80, 100);
  for (let step = 0; step < 60; step++) advance(16);
  const high = shown();
  progress.received(10, 100);
  advance(16);
  assert.ok(shown() >= high);
});

test("the compile estimate eases out and never reaches the end of its segment", () => {
  assert.equal(compileFraction(0, 1000), 0);
  assert.ok(compileFraction(1000, 1000) > 0.9);
  assert.ok(compileFraction(1e9, 1000) < 1);
});

test("the total is the identity Content-Length, else the package's recorded size", () => {
  const response = (headers) => ({headers: new Headers(headers)});
  assert.equal(wasmTotal(response({"content-length": "123"}), 999), 123);
  assert.equal(wasmTotal(response({"content-length": "50", "content-encoding": "br"}), 999), 999);
  assert.equal(wasmTotal(response({}), 999), 999);
  assert.equal(wasmTotal(response({"content-encoding": "identity"}), 0), 0);
});

test("segments come from the launch style variables", () => {
  const values = {"--launch-download-end": "0.5", "--launch-wasm-end": "0.75"};
  assert.deepEqual(launchSegments({getPropertyValue: (name) => values[name]}), segments);
});

test("the counting stream passes every byte through and reports the end once", async () => {
  const chunks = [new Uint8Array(3), new Uint8Array(5)];
  const source = new Response(new ReadableStream({
    start(controller) { for (const chunk of chunks) controller.enqueue(chunk); controller.close(); },
  }));
  const counts = [];
  let ended = 0;
  const wrapped = countedWasm(source, (bytes) => counts.push(bytes), () => { ended++; });
  assert.equal(wrapped.headers.get("content-type"), "application/wasm");
  assert.equal((await wrapped.arrayBuffer()).byteLength, 8);
  assert.deepEqual(counts, [3, 8]);
  assert.equal(ended, 1);
});
