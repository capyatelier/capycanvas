import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { createPackagedFilesClient, packagedCacheName } from "./packaged-files.js";

const sha = (data) => createHash("sha256").update(data).digest("hex");

function memoryCaches() {
  const stores = new Map();
  return {
    stores,
    open: async (name) => {
      if (!stores.has(name)) stores.set(name, new Map());
      const map = stores.get(name);
      return {
        match: async (url) => {
          const buf = map.get(String(url));
          return buf ? new Response(buf) : undefined;
        },
        put: async (url, response) => {
          map.set(String(url), new Uint8Array(await response.arrayBuffer()));
        },
        delete: async (url) => map.delete(String(url)),
      };
    },
  };
}

test("background prefetch fetches low-priority files a few at a time and skips cached hashes on resume", async () => {
  const files = {
    "a.woff2": Buffer.from("font-a-bytes"),
    "b.woff2": Buffer.from("font-b-bytes"),
    "c.woff2": Buffer.from("font-c-bytes"),
    "d.woff2": Buffer.from("font-d-bytes"),
  };
  const manifest = {
    schema: 1,
    files: Object.fromEntries(Object.entries(files).map(([name, data]) => {
      const hash = sha(data);
      return [name, { path: `packaged/${hash}.woff2`, size: data.length, sha256: hash }];
    })),
  };
  const baseUrl = "https://example.test/app/";
  const cachesApi = memoryCaches();
  let inFlightNow = 0;
  let maxConcurrent = 0;
  const fetches = [];
  const fetchFn = async (url, init) => {
    const href = String(url);
    if (href.endsWith("packaged-files.json")) {
      return new Response(JSON.stringify(manifest), { status: 200 });
    }
    inFlightNow += 1;
    maxConcurrent = Math.max(maxConcurrent, inFlightNow);
    fetches.push({ href, priority: init?.priority, cache: init?.cache });
    await new Promise((resolve) => setTimeout(resolve, 5));
    inFlightNow -= 1;
    const match = Object.values(manifest.files).find((e) => new URL(e.path, baseUrl).href === href);
    const name = Object.keys(manifest.files).find((k) => manifest.files[k] === match);
    return new Response(files[name], { status: 200 });
  };

  const client = createPackagedFilesClient({
    baseUrl,
    cachesApi,
    fetchFn,
    digestHex: async (bytes) => sha(bytes),
    concurrency: 2,
    scheduleBackground: (fn) => setTimeout(fn, 0),
  });
  client.startBackground();
  await new Promise((resolve) => setTimeout(resolve, 60));
  await client.whenBackgroundIdle();

  assert.equal(fetches.length, 4);
  assert.ok(fetches.every((item) => item.priority === "low" && item.cache === "no-store"));
  assert.ok(maxConcurrent <= 2, `concurrency capped at 2, observed ${maxConcurrent}`);

  fetches.length = 0;
  const resumed = createPackagedFilesClient({
    baseUrl,
    cachesApi,
    fetchFn,
    digestHex: async (bytes) => sha(bytes),
    concurrency: 2,
    scheduleBackground: (fn) => setTimeout(fn, 0),
  });
  resumed.startBackground();
  await new Promise((resolve) => setTimeout(resolve, 30));
  await resumed.whenBackgroundIdle();
  assert.equal(fetches.length, 0, "already-cached hashes are skipped without re-fetching");

  const offline = createPackagedFilesClient({
    baseUrl,
    cachesApi,
    fetchFn: async (url) => {
      if (String(url).endsWith("packaged-files.json")) {
        return new Response(JSON.stringify(manifest), { status: 200 });
      }
      throw new Error("offline");
    },
    digestHex: async (bytes) => sha(bytes),
  });
  assert.deepEqual(Buffer.from(await offline.read("c.woff2")), files["c.woff2"]);
});

test("on-demand read jumps ahead of background prefetch and verifies size and SHA-256", async () => {
  const a = Buffer.from("alpha");
  const b = Buffer.from("bravo");
  const c = Buffer.from("charlie");
  const manifest = {
    schema: 1,
    files: {
      "a.bin": { path: `packaged/${sha(a)}.bin`, size: a.length, sha256: sha(a) },
      "b.bin": { path: `packaged/${sha(b)}.bin`, size: b.length, sha256: sha(b) },
      "c.bin": { path: `packaged/${sha(c)}.bin`, size: c.length, sha256: sha(c) },
    },
  };
  const baseUrl = "https://example.test/draw/";
  const cachesApi = memoryCaches();
  const order = [];
  const tasks = [];
  const fetchFn = async (url, init) => {
    const href = String(url);
    if (href.endsWith("packaged-files.json")) return new Response(JSON.stringify(manifest), { status: 200 });
    order.push({ href, priority: init?.priority });
    const data = href.includes(sha(a)) ? a : href.includes(sha(b)) ? b : c;
    return new Response(data, { status: 200 });
  };
  const client = createPackagedFilesClient({
    baseUrl,
    cachesApi,
    fetchFn,
    digestHex: async (bytes) => sha(bytes),
    concurrency: 1,
    scheduleBackground: (fn) => tasks.push(fn),
  });
  client.startBackground();
  const got = await client.read("c.bin");
  assert.deepEqual(Buffer.from(got), c);
  assert.equal(order[0].priority, "high");
  assert.ok(order[0].href.includes(sha(c)));

  const corruptClient = createPackagedFilesClient({
    baseUrl,
    cachesApi: memoryCaches(),
    fetchFn: async (url) => {
      if (String(url).endsWith("packaged-files.json")) return new Response(JSON.stringify(manifest), { status: 200 });
      return new Response(Buffer.from("corrupted"), { status: 200 });
    },
    digestHex: async (bytes) => sha(bytes),
  });
  await assert.rejects(() => corruptClient.read("a.bin"), { code: "corrupt" });
  assert.equal(packagedCacheName("https://example.test/draw/index.html"), "capycanvas-packaged:https://example.test/draw/");
});

test("background prefetch does not start without Cache Storage and stops at first failed cache.put while named reads still work", async () => {
  const files = {
    "a.woff2": Buffer.from("font-a-bytes"),
    "b.woff2": Buffer.from("font-b-bytes"),
    "c.woff2": Buffer.from("font-c-bytes"),
  };
  const manifest = {
    schema: 1,
    files: Object.fromEntries(Object.entries(files).map(([name, data]) => {
      const hash = sha(data);
      return [name, { path: `packaged/${hash}.woff2`, size: data.length, sha256: hash }];
    })),
  };
  const baseUrl = "https://example.test/app/";
  const makeFetch = (log) => async (url, init) => {
    const href = String(url);
    log.push({ href, cache: init?.cache });
    if (href.endsWith("packaged-files.json")) {
      return new Response(JSON.stringify(manifest), { status: 200 });
    }
    const match = Object.values(manifest.files).find((e) => new URL(e.path, baseUrl).href === href);
    const name = Object.keys(manifest.files).find((k) => manifest.files[k] === match);
    return new Response(files[name], { status: 200 });
  };

  const noCacheLog = [];
  const noCacheClient = createPackagedFilesClient({
    baseUrl,
    cachesApi: null,
    fetchFn: makeFetch(noCacheLog),
    digestHex: async (bytes) => sha(bytes),
    concurrency: 1,
    scheduleBackground: (fn) => setTimeout(fn, 0),
  });
  noCacheClient.startBackground();
  await new Promise((resolve) => setTimeout(resolve, 25));
  await noCacheClient.whenBackgroundIdle();
  assert.equal(noCacheLog.length, 0, "background prefetch must not run without Cache Storage");
  assert.deepEqual(Buffer.from(await noCacheClient.read("b.woff2")), files["b.woff2"]);
  assert.ok(noCacheLog.some((item) => item.href.includes(sha(files["b.woff2"])) && item.cache === "no-store"));

  const quotaLog = [];
  const quotaCaches = {
    open: async () => ({
      match: async () => undefined,
      put: async () => { throw new Error("QuotaExceededError"); },
      delete: async () => false,
    }),
  };
  const quotaClient = createPackagedFilesClient({
    baseUrl,
    cachesApi: quotaCaches,
    fetchFn: makeFetch(quotaLog),
    digestHex: async (bytes) => sha(bytes),
    concurrency: 1,
    scheduleBackground: (fn) => setTimeout(fn, 0),
  });
  quotaClient.startBackground();
  await new Promise((resolve) => setTimeout(resolve, 40));
  await quotaClient.whenBackgroundIdle();
  const payloadFetches = quotaLog.filter((item) => !item.href.endsWith("packaged-files.json"));
  assert.equal(payloadFetches.length, 1, "background prefetch must stop after the first failed cache.put");
  assert.deepEqual(Buffer.from(await quotaClient.read("c.woff2")), files["c.woff2"]);
});
