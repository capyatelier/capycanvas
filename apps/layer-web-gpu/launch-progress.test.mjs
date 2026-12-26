import assert from "node:assert/strict";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {createServer} from "node:http";
import test from "node:test";
import {runInNewContext} from "node:vm";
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
  }), {headers: {"content-type": "application/wasm"}});
  const counts = [];
  let ended = 0, finish;
  const done = new Promise((resolve) => { finish = resolve; });
  const passed = countedWasm(source, (bytes) => counts.push(bytes), () => { ended++; finish(); });
  assert.equal(passed, source);
  assert.equal(passed.headers.get("content-type"), "application/wasm");
  assert.equal((await passed.arrayBuffer()).byteLength, 8);
  await done;
  assert.deepEqual(counts, [3, 8]);
  assert.equal(ended, 1);
});

test("countedWasm keeps the fetched Response URL and basic type while counting a single download", async (t) => {
  let requests = 0;
  const server = createServer((request, response) => {
    requests++;
    response.writeHead(200, {"content-type": "application/wasm"});
    response.write(Buffer.from([0, 97, 115]));
    setTimeout(() => response.end(Buffer.from([109, 1, 0, 0, 0])), 10);
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());

  const url = `http://127.0.0.1:${server.address().port}/app.wasm`;
  const fetched = await fetch(url);
  const counts = [];
  let ended = 0, finish;
  const done = new Promise((resolve) => { finish = resolve; });
  const passed = countedWasm(fetched, (bytes) => counts.push(bytes), () => { ended++; finish(); });
  assert.equal(passed, fetched);
  assert.equal(passed.url, url);
  assert.equal(passed.type, "basic");
  assert.equal(passed.headers.get("content-type"), "application/wasm");
  assert.deepEqual(new Uint8Array(await passed.arrayBuffer()), new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
  await done;
  assert.deepEqual(counts, [3, 8]);
  assert.equal(ended, 1);
  assert.equal(requests, 1);

  let emptyEnded = 0;
  const empty = new Response(null);
  assert.equal(countedWasm(empty, () => assert.fail("no bytes expected"), () => { emptyEnded++; }), empty);
  assert.equal(emptyEnded, 1);
});

function firstPaintCover(system, saved) {
  const page = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const script = page.match(/<script>([^<]*localStorage[^<]*)<\/script>/)?.[1];
  const style = page.match(/<style>([^<]*--launch-background:[^<]*)<\/style>/)?.[1];
  assert.ok(script && style, "index.html declares the launch cover before its scripts load");
  const dataset = {};
  runInNewContext(script, {document: {documentElement: {dataset}}, localStorage: {getItem: (key) => saved[key] ?? null}});
  const attribute = (name) => dataset[name.replace(/-(\w)/g, (_, letter) => letter.toUpperCase())];
  const matches = (selector) => [...selector.matchAll(/(:not\()?\[data-([\w-]+)(?:="(\w+)")?\]/g)]
    .every(([, not, name, value]) => !not === (value === undefined ? attribute(name) !== undefined : attribute(name) === value));
  const rules = [];
  let media = null;
  for (const [token, scheme, selector, body] of style.matchAll(/@media \(prefers-color-scheme: (\w+)\) \{|(:root[^{}]*)\{([^}]*)\}|\}/g)) {
    if (scheme) media = scheme;
    else if (token === "}") media = null;
    else if ((media ?? system) === system && matches(selector)) rules.push({specificity: selector.split("[").length, body});
  }
  const variables = Object.fromEntries(rules.sort((a, b) => a.specificity - b.specificity)
    .flatMap(({body}) => [...body.matchAll(/--launch-(\w+): ([^;]+);/g)].map(([, name, value]) => [name, value])));
  return {background: variables.background, mark: variables.mark};
}

test("the first frame paints the launch cover of the saved theme, else the system's, and of the last view", () => {
  const covers = new Map();
  const light = (hex) => parseInt(hex.slice(1, 3), 16) > 127;
  for (const system of ["light", "dark"]) for (const hint of [null, "light", "dark"]) for (const screen of [null, "gallery", "canvas"]) {
    const saved = {"capy-theme-hint": hint, "layer.preferences.v1": screen && JSON.stringify({last_view: {screen}})};
    const key = `${hint ?? system} ${screen ?? "gallery"}`, cover = firstPaintCover(system, saved);
    assert.match(`${cover.background} ${cover.mark}`, /^#[0-9a-f]{6} #[0-9a-f]{6}$/, key);
    assert.equal(light(cover.background), (hint ?? system) === "light", `${key} background ${cover.background}`);
    assert.equal(light(cover.mark), (hint ?? system) === "dark", `${key} mark ${cover.mark}`);
    if (!covers.has(key)) covers.set(key, cover);
    assert.deepEqual(cover, covers.get(key), `${key} under the system ${system}`);
  }
  assert.equal(new Set([...covers.values()].map((cover) => cover.background)).size, 4, "gallery and drawing covers differ in each theme");
});
