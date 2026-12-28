import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync, rmSync, readFileSync, readdirSync, symlinkSync } from "node:fs";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, extname, join, posix } from "node:path";
import { runInNewContext } from "node:vm";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { checkRuntime, dependencyNotices, filesIn, fingerprintAssets, writeWorker } from "./package.mjs";

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "capy-package-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, "index.html"), "drawing");
  writeFileSync(join(dir, "app.js"), "export const app = true;");
  return dir;
}

function runtimeFixture(t, changes = {}) {
  const dir = mkdtempSync(join(tmpdir(), "capy-assets-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const [path, data] of Object.entries({
    "app.js": 'import {alpha} from "./alpha.js"; import {beta} from "./beta.js"; import {loader} from "./loader.js"; import {stable} from "./stable.js";',
    "alpha.js": 'import {leaf} from "./shared.js"; export const alpha = leaf;',
    "beta.js": 'import {leaf} from "./shared.js"; export const beta = leaf;',
    "shared.js": 'export {leaf} from "./leaf.js";',
    "leaf.js": 'export const leaf = true;',
    "stable.js": 'export const stable = true;',
    "loader.js": 'import {leaf} from "./nested/tool.js"; export const loader = new Worker(new URL("./worker.js", import.meta.url)); new URL("./pkg/layer_web_bg.wasm", import.meta.url);',
    "nested/tool.js": 'export {leaf} from "../leaf.js";',
    "worker.js": 'import init from "./pkg/layer_web.js"; await import("./shared.js");',
    "pkg/layer_web.js": "export default new URL('layer_web_bg.wasm', import.meta.url);",
    "pkg/layer_web_bg.wasm": Buffer.from([0, 97, 115, 109]),
    ...changes,
  })) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), data);
  }
  return dir;
}

test("every runtime filename hashes its final bytes and all dependency references follow it", (t) => {
  const dir = runtimeFixture(t), names = fingerprintAssets(dir);
  assert.deepEqual(filesIn(dir).sort(), Object.values(names).sort(), "No unversioned runtime copies remain");
  for (const [original, name] of Object.entries(names)) {
    const hash = createHash("sha256").update(readFileSync(join(dir, name))).digest("hex").slice(0, 20);
    const extension = extname(original);
    assert.equal(name, `${original.slice(0, -extension.length)}.${hash}${extension}`);
  }
  assertResolved(dir, names);
  assert.ok(readFileSync(join(dir, names["pkg/layer_web.js"]), "utf8").includes(names["pkg/layer_web_bg.wasm"].slice(4)));
  assert.deepEqual(fingerprintAssets(runtimeFixture(t)), names, "An identical rebuild keeps every URL stable");
});

function assertResolved(dir, names) {
  const files = new Set(filesIn(dir));
  for (const name of Object.values(names).filter(path => path.endsWith(".js"))) {
    const source = readFileSync(join(dir, name), "utf8");
    for (const [, dependency] of source.matchAll(/\b(?:from\s*|import\(\s*)["'](\.[^"']+)["']/g))
      assert.ok(files.has(posix.join(posix.dirname(name), dependency)), `${name} imports missing ${dependency}`);
    for (const [, dependency] of source.matchAll(/new URL\(["']([^"']+)["'],\s*import\.meta\.url\)/g))
      assert.ok(files.has(posix.join(posix.dirname(name), dependency)), `${name} references missing ${dependency}`);
  }
}

test("production module imports and worker URLs resolve to packaged files", (t) => {
  const modules = readdirSync(new URL("./", import.meta.url)).filter(path => path.endsWith(".js") && path !== "sw.js");
  const dir = runtimeFixture(t, Object.fromEntries([...modules.map(path => [path, readFileSync(new URL(path, import.meta.url), "utf8")]),
    ["packaged-files.json", '{"schema":1,"files":{}}\n'],
    ["pkg/layer_web_gpu.js", "export default new URL('layer_web_gpu_bg.wasm', import.meta.url);"],
    ["pkg/layer_web_gpu_bg.wasm", Buffer.from([0, 97, 115, 109])]]));
  const names = fingerprintAssets(dir);
  assertResolved(dir, names);
  assert.ok(["start.js", "workspace-worker.js", "workspace-store.js", "gpu.js", "packaged-files.json"].every(path => names[path]));
});

test("new modules and imports package without changing the packager", (t) => {
  const dir = runtimeFixture(t, {
    "extra.js": 'import {leaf} from "./shared.js"; export const worker = new URL("./extra-worker.js", import.meta.url);',
    "extra-worker.js": 'import init from "./pkg/layer_web.js"; await import("./leaf.js");',
    "alpha.js": 'import {leaf} from "./shared.js"; import {worker} from "./extra.js";',
    "beta.js": 'import {leaf} from "./shared.js"; await import("./stable.js");',
  });
  const names = fingerprintAssets(dir);
  assertResolved(dir, names);
  const references = (path, dependency) => readFileSync(join(dir, names[path]), "utf8").includes(`./${names[dependency]}`);
  assert.ok(references("alpha.js", "extra.js") && references("extra.js", "extra-worker.js") && references("extra-worker.js", "leaf.js"));
  assert.ok(references("beta.js", "stable.js"), "A new import between existing modules follows its hash");
});

test("changed assets propagate to their consumers and worker version, not unrelated assets", (t) => {
  const source = runtimeFixture(t), original = runtimeFixture(t), names = fingerprintAssets(original), first = writeWorker(original);
  for (const path of Object.keys(names)) {
    const dir = runtimeFixture(t, { [path]: Buffer.concat([readFileSync(join(source, path)), Buffer.from("\n/* changed */")]) });
    const next = fingerprintAssets(dir);
    assert.notEqual(next[path], names[path], path);
    if (path !== "stable.js") assert.equal(next["stable.js"], names["stable.js"], "Unchanged dependencies retain their URL");
    assert.equal(next["style.css"] === names["style.css"], !["style.css", "icons/pen.svg"].includes(path));
    assert.equal(next["app.js"] === names["app.js"], path === "style.css", "Module/artwork changes invalidate their consumer");
    for (const consumer of ["alpha.js", "beta.js"])
      assert.equal(next[consumer] === names[consumer], ![consumer, "shared.js", "leaf.js"].includes(path), `${consumer} follows shared dependencies`);
    assert.equal(next["pkg/layer_web.js"] === names["pkg/layer_web.js"], !["pkg/layer_web.js", "pkg/layer_web_bg.wasm"].includes(path));
    assert.notEqual(writeWorker(dir).version, first.version, "Every content change updates the PWA cache version");
  }
});

test("unresolved references, cycles or changed rewrite anchors fail packaging rather than shipping stale references", (t) => {
  assert.throws(() => fingerprintAssets(runtimeFixture(t, { "alpha.js": 'import "./missing.js";' })), /alpha\.js references missing \.\/missing\.js/);
  assert.throws(() => fingerprintAssets(runtimeFixture(t, { "alpha.js": 'new URL("./missing-worker.js", import.meta.url);' })), /references missing \.\/missing-worker\.js/);
  assert.throws(() => fingerprintAssets(runtimeFixture(t, { "shared.js": 'import "./alpha.js";' })), /Module cycle cannot be fingerprinted: .*alpha\.js/);
});

test("worker version covers every file and is stable across repeat builds", (t) => {
  const dir = fixture(t);
  const first = writeWorker(dir);
  assert.deepEqual(first.files.map((f) => f.path), ["app.js", "index.html"]);
  assert.equal(writeWorker(dir).version, first.version);
  const template = readFileSync(new URL("sw.js", import.meta.url), "utf8");
  assert.notEqual(writeWorker(dir, template + "\n// worker-only update").version, first.version);
  assert.ok(first.files.every((file) => /^sha256-/.test(file.integrity)));
  writeFileSync(join(dir, "app.js"), "different");
  assert.notEqual(writeWorker(dir).version, first.version);
  assert.ok(!readFileSync(join(dir, "sw.js"), "utf8").includes("__CAPY_"));
});

test("publication rejects symbolic links", (t) => {
  const dir = fixture(t);
  symlinkSync(process.platform === "win32" ? dir : join(dir, "index.html"), join(dir, "link"), process.platform === "win32" ? "junction" : "file");
  assert.throws(() => filesIn(dir), /Not a regular/);
});

test("runtime rejects embedded private paths and keys", () => {
  for (const text of ["/home/example/code/lib.rs", "/Users/example/src", "C:\\Users\\example\\src", "-----BEGIN PRIVATE KEY-----"])
    assert.throws(() => checkRuntime(Buffer.from(text), "fixture"), /Private path or key/);
  checkRuntime(Buffer.from("/cargo/registry/library.rs /capycanvas/crates/lib.rs"), "public");
});

test("dependency notices require original text and exclude private metadata", () => {
  const license = { name: "MIT", text: "Copyright <owner> & contributors", source_path: "/private/LICENSE",
    used_by: [{ crate: { name: "example", version: "1.0", source: "registry", manifest_path: "/private/Cargo.toml" } }] };
  const html = dependencyNotices([license]);
  assert.ok(html.includes("Copyright &lt;owner&gt; &amp; contributors"));
  assert.ok(!html.includes("/private"));
  assert.throws(() => dependencyNotices([{ ...license, source_path: null }]), /Missing original/);
  assert.throws(() => dependencyNotices([{ ...license, text: "Copyright <year> <copyright holders>" }]), /Missing original/);
  assert.equal(dependencyNotices([{ ...license, source_path: null, used_by: [{ crate: { source: null } }] }]), "");
  const vendored = { ...license, used_by: [{ crate: { name: "rust_h265", version: "0.1.0", source: null,
    manifest_path: fileURLToPath(new URL("../../vendor/rust_h265/Cargo.toml", import.meta.url)) } }] };
  assert.ok(dependencyNotices([vendored]).includes("rust_h265"));
  assert.throws(() => dependencyNotices([{ ...vendored, source_path: null }]), /Missing original/);
});

test("the pinned zune-core notice preserves its complete alternative and rejects version drift", () => {
  const crate = { name:"zune-core", version:"0.4.12", source:"registry", license:"MIT OR Apache-2.0 OR Zlib" };
  const notice = { name:"MIT", source_path:null, text:"Copyright <year> <copyright holders>", used_by:[{crate}] };
  const html = dependencyNotices([notice]);
  assert.ok(html.includes("Zlib License") && html.includes("zune-core 0.4.12") && html.includes("f8fbb123d5ed04441e8324a555bfcda0cb1bd28f"));
  assert.ok(html.includes("This notice may not be removed"));
  assert.throws(() => dependencyNotices([{...notice,used_by:[{crate:{...crate,version:"0.4.13"}}]}]), /Revalidate/);
});

function workerFixture(t) {
  const dir = fixture(t), {version} = writeWorker(dir);
  const scope = "https://example.test/draw/", prefix = `capycanvas:${scope}:`, current = prefix + version;
  const stores = new Map(), handlers = {}, deleted = [], requests = [], installed = [];
  const state = {launching: null, clients: [], skipped: false, claimed: false, failInstall: false,
    network: async () => new Response("fresh HTML", {headers: {"Content-Type": "text/html"}})};
  const put = (key, path, body) => {
    if (!stores.has(key)) stores.set(key, new Map());
    stores.get(key).set(new URL(path, scope).href, body);
  };
  runInNewContext(readFileSync(join(dir, "sw.js"), "utf8"), {
    URL, Request, Response, AbortController, setTimeout, clearTimeout,
    navigator: {locks: {request: async (name, run) => { assert.equal(name, `capycanvas-launch:${scope}`); await state.launching; return run(); }}},
    fetch: async (request, options) => { requests.push({request, options}); return state.network(request, options); },
    self: {registration: {scope}, addEventListener: (name, fn) => {handlers[name] = fn;},
      skipWaiting: async () => {state.skipped = true;},
      clients: {claim: async () => {state.claimed = true;}, matchAll: async () => state.clients}},
    caches: {
      keys: async () => [...stores.keys()],
      delete: async key => {deleted.push(key); return stores.delete(key);},
      match: async (url, {cacheName}) => {
        const body = stores.get(cacheName)?.get(url);
        return body === undefined ? undefined : new Response(body);
      },
      open: async key => {
        if (!stores.has(key)) stores.set(key, new Map());
        const map = stores.get(key);
        return {
          keys: async () => [...map.keys()].map(url => ({url})),
          delete: async req => map.delete(typeof req === "string" ? req : req.url),
          addAll: async requests => {
            installed.push(...requests);
            if (state.failInstall) throw Error("incomplete deployment");
            for (const request of requests) put(key, request.url, "complete package");
          },
        };
      },
    },
  });
  const lifetime = async name => {
    let pending;
    handlers[name]({waitUntil: promise => {pending = promise;}});
    await pending;
  };
  async function request(path, options = {}) {
    let response; const pending = [];
    const request = {url: new URL(path, scope).href, method: "GET", mode: "cors", ...options};
    handlers.fetch({request, resultingClientId: "arriving", respondWith: promise => {response = promise;},
      waitUntil: promise => pending.push(promise)});
    await Promise.all(pending);
    return response;
  }
  return {scope, prefix, current, state, stores, put, request, lifetime, deleted, requests, installed};
}

test("complete installation activates automatically without deleting open tabs' assets", async t => {
  const w = workerFixture(t);
  w.put(w.prefix + "old", "index.html", "old");
  w.state.clients = [{id: "drawing", url: w.scope}];
  await w.lifetime("install"); await w.lifetime("activate");
  assert.ok(w.state.skipped && w.state.claimed);
  assert.deepEqual(w.deleted, []);
  assert.ok(w.installed.every(r => r.url.startsWith(w.scope) && r.cache === "no-cache" && r.integrity));
});

test("installation leaves the line to a page that is still launching", async t => {
  const w = workerFixture(t);
  let launched;
  w.state.launching = new Promise(resolve => { launched = resolve; });
  const install = w.lifetime("install");
  await new Promise(resolve => setTimeout(resolve, 5));
  assert.equal(w.installed.length, 0);
  launched();
  await install;
  assert.ok(w.installed.length > 0 && w.state.skipped);
});

test("startup and refresh revalidate HTML without replacing the complete offline fallback", async t => {
  const w = workerFixture(t);
  w.put(w.current, "index.html", "complete offline HTML");
  for (const path of ["./", "index.html", "./?refresh=123"]) {
    assert.equal(await (await w.request(path, {mode: "navigate"})).text(), "fresh HTML");
  }
  assert.ok(w.requests.every(({options}) => options.cache === "no-cache"));
  assert.equal(w.stores.get(w.current).get(w.scope + "index.html"), "complete offline HTML");
  for (const network of [async () => {throw Error("offline");},
    async () => new Response("down", {status: 503}), async () => new Response("missing", {status: 404}),
    async () => new Response("not HTML", {headers: {"Content-Type": "text/plain"}})]) {
    w.state.network = network;
    assert.equal(await (await w.request("./", {mode: "navigate"})).text(), "complete offline HTML");
  }
  w.stores.delete(w.current);
  assert.equal((await w.request("./", {mode: "navigate"})).status, 503);
});

test("a stalled network navigation times out to the offline package", async t => {
  const w = workerFixture(t);
  w.put(w.current, "index.html", "offline");
  w.state.network = (_, {signal}) => new Promise((resolve, reject) => {
    signal.addEventListener("abort", () => reject(signal.reason), {once: true});
  });
  assert.equal(await (await w.request("./", {mode: "navigate"})).text(), "offline");
  assert.ok(w.requests[0].options.signal.aborted);
});

test("old and new fingerprinted resources coexist, including before a new worker installs", async t => {
  const w = workerFixture(t), old = "assets/old.11111111111111111111.js", fresh = "assets/new.22222222222222222222.js";
  w.put(w.prefix + "old", old, "old bytes");
  w.put(w.current, "index.html", "complete HTML");
  // A neighboring installation must never satisfy this worker's requests.
  w.put("capycanvas:" + w.scope + "nested/:other", fresh, "neighbor bytes");
  w.state.network = async () => new Response("new network bytes");
  assert.equal(await (await w.request(old)).text(), "old bytes");
  assert.equal(await (await w.request(fresh)).text(), "new network bytes");
  assert.equal(w.requests.length, 1);
  assert.equal(await w.request("user-project.json"), undefined);
  assert.equal(await w.request("assets/unversioned.js"), undefined);
  assert.equal(await w.request("https://example.test/other/assets/x.11111111111111111111.js"), undefined);
  assert.equal(await w.request(old, {method: "POST"}), undefined);
});

test("a fingerprinted resource missing from every cache is fetched as the worker's own request, not the page's", async t => {
  const w = workerFixture(t), wasm = "assets/pkg/app_bg.33333333333333333333.wasm";
  w.state.network = async () => new Response("wasm bytes", {headers: {"Content-Type": "application/wasm"}});
  const response = await w.request(wasm, {referrer: "https://example.test/draw/", integrity: "sha256-page"});
  assert.equal(await response.text(), "wasm bytes");
  assert.deepEqual(w.requests.map(({request, options}) => [request, options]), [[w.scope + wasm, undefined]]);
});

test("obsolete releases are collected only at a cold navigation, never a newer install or neighboring app", async t => {
  const w = workerFixture(t), old = w.prefix + "old", neighbor = "capycanvas:" + w.scope + "nested/:old", newer = w.prefix + "installing";
  for (const key of [old, neighbor, w.current, newer]) w.put(key, "index.html", key);
  w.state.clients = [{id: "old-page", url: w.scope}];
  await w.request("./", {mode: "navigate"});
  assert.deepEqual(w.deleted, []);
  w.state.clients = [{id: "arriving", url: w.scope}];
  await w.request("./", {mode: "navigate"});
  assert.deepEqual(w.deleted, [old]);
  assert.ok(w.stores.has(neighbor) && w.stores.has(w.current) && w.stores.has(newer));
});

test("failed installation neither activates nor deletes a previously usable cache", async t => {
  const w = workerFixture(t), old = w.prefix + "old";
  w.put(old, "index.html", "old");
  w.state.failInstall = true;
  await assert.rejects(w.lifetime("install"), /incomplete deployment/);
  assert.deepEqual(w.deleted, [w.current]);
  assert.ok(w.stores.has(old));
  assert.equal(w.state.skipped, false);
  // Reinstalling a retained release (rollback) must not destroy its old cache.
  w.put(w.current, "index.html", "retained rollback");
  await assert.rejects(w.lifetime("install"), /incomplete deployment/);
  assert.equal(w.stores.get(w.current).get(w.scope + "index.html"), "retained rollback");
});

test("packaged payloads stay outside the worker startup precache list while the fingerprinted manifest stays included", (t) => {
  const dir = fixture(t);
  mkdirSync(join(dir, "packaged"), { recursive: true });
  mkdirSync(join(dir, "assets"), { recursive: true });
  const hash = "a".repeat(64);
  writeFileSync(join(dir, "packaged", `${hash}.woff2`), Buffer.from("wOF2"));
  const manifestPath = "assets/packaged-files.0123456789abcdef0123.json";
  writeFileSync(join(dir, manifestPath), JSON.stringify({
    schema: 1,
    files: { "fonts/Test.woff2": { path: `packaged/${hash}.woff2`, size: 4, sha256: hash } },
  }));
  const { files } = writeWorker(dir);
  const paths = files.map((file) => file.path);
  assert.ok(paths.includes(manifestPath));
  assert.ok(!paths.some((path) => path.startsWith("packaged/")));
});

test("shared packaged cache serves offline across two releases and drops a hash only when no installed release lists it", async (t) => {
  const w = workerFixture(t);
  const oldRelease = w.prefix + "old";
  const packagedCache = `capycanvas-packaged:${w.scope}`;
  const oldManifest = "assets/packaged-files.11111111111111111111.json";
  const newManifest = "assets/packaged-files.22222222222222222222.json";
  const sharedPath = `packaged/${"1".repeat(64)}.woff2`;
  const oldOnlyPath = `packaged/${"2".repeat(64)}.json`;
  const newOnlyPath = `packaged/${"3".repeat(64)}.json`;

  w.put(oldRelease, "index.html", "old HTML");
  w.put(oldRelease, oldManifest, JSON.stringify({
    schema: 1,
    files: {
      "fonts/Shared.woff2": { path: sharedPath, size: 6, sha256: "1".repeat(64) },
      "credits.json": { path: oldOnlyPath, size: 5, sha256: "2".repeat(64) },
    },
  }));
  w.put(w.current, "index.html", "new HTML");
  w.put(w.current, newManifest, JSON.stringify({
    schema: 1,
    files: {
      "fonts/Shared.woff2": { path: sharedPath, size: 6, sha256: "1".repeat(64) },
      "credits.json": { path: newOnlyPath, size: 5, sha256: "3".repeat(64) },
    },
  }));
  w.put(packagedCache, sharedPath, "shared");
  w.put(packagedCache, oldOnlyPath, "oldv1");
  w.put(packagedCache, newOnlyPath, "newv2");

  w.state.network = async () => { throw Error("offline"); };
  assert.equal(JSON.parse(await (await w.request(oldManifest)).text()).files["credits.json"].path, oldOnlyPath);
  assert.equal(JSON.parse(await (await w.request(newManifest)).text()).files["credits.json"].path, newOnlyPath);
  assert.equal(await (await w.request(sharedPath)).text(), "shared");
  assert.equal(await (await w.request(oldOnlyPath)).text(), "oldv1");
  assert.equal(await (await w.request(newOnlyPath)).text(), "newv2");

  w.state.clients = [{ id: "old-tab", url: w.scope }];
  await w.request("./", { mode: "navigate" });
  assert.ok(w.stores.get(packagedCache).has(w.scope + oldOnlyPath));
  assert.ok(w.stores.get(packagedCache).has(w.scope + sharedPath));

  w.state.clients = [{ id: "arriving", url: w.scope }];
  await w.request("./", { mode: "navigate" });
  assert.deepEqual(w.deleted, [oldRelease]);
  assert.ok(!w.stores.get(packagedCache).has(w.scope + oldOnlyPath));
  assert.ok(w.stores.get(packagedCache).has(w.scope + sharedPath));
  assert.ok(w.stores.get(packagedCache).has(w.scope + newOnlyPath));
});
