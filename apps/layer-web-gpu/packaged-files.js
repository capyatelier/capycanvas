export const PACKAGED_CACHE_PREFIX = "capycanvas-packaged:";
export const PACKAGED_MANIFEST_FILE = "packaged-files.json";

const CONTENT_TYPES = {
  ".json": "application/json",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".ttc": "font/collection",
  ".png": "image/png",
};

const FIRST_RETRY_MS = 2000;
const LAST_RETRY_MS = 60000;

function defaultWatchConnection(retry) {
  if (typeof document === "undefined") return;
  addEventListener("online", retry);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) retry();
  });
}

function contentTypeFor(path) {
  const dot = path.lastIndexOf(".");
  return (dot >= 0 && CONTENT_TYPES[path.slice(dot).toLowerCase()]) || "application/octet-stream";
}

function bytesToHex(buffer) {
  const bytes = new Uint8Array(buffer);
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += bytes[i].toString(16).padStart(2, "0");
  }
  return out;
}

async function defaultDigest(bytes, subtle) {
  return bytesToHex(await subtle.digest("SHA-256", bytes));
}

function packagedError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function defaultScheduleBackground(fn) {
  if (typeof requestIdleCallback === "function") {
    requestIdleCallback(() => fn(), { timeout: 250 });
  } else {
    setTimeout(fn, 0);
  }
}

export function packagedCacheName(scopeUrl) {
  const normalized = new URL("./", scopeUrl).href;
  return PACKAGED_CACHE_PREFIX + normalized;
}

export function createPackagedFilesClient({
  baseUrl = typeof document !== "undefined" ? new URL("./", document.baseURI).href : "https://localhost/",
  manifestUrl = new URL(PACKAGED_MANIFEST_FILE, baseUrl).href,
  cacheName = packagedCacheName(baseUrl),
  fetchFn = (input, init) => fetch(input, init),
  cachesApi = typeof caches !== "undefined" ? caches : null,
  digestHex = (bytes) => defaultDigest(bytes, crypto.subtle),
  concurrency = 6,
  scheduleBackground = defaultScheduleBackground,
  schedule = (fn, ms) => setTimeout(fn, ms),
  cancel = (timer) => clearTimeout(timer),
  watchConnection = defaultWatchConnection,
} = {}) {
  let manifestPromise = null;
  let manifestBytesPromise = null;
  let cachePromise = null;
  let cacheWritesFailed = false;
  let backgroundStarted = false;
  let backgroundRunning = false;
  let activeDemand = 0;
  let backgroundQueue = [];
  let activeBackground = 0;
  let backgroundWaiters = [];
  const inFlight = new Map();
  let retryDelay = FIRST_RETRY_MS;
  let retry = null;

  function waitBeforeRetry() {
    if (!retry) {
      const waiting = {};
      waiting.over = new Promise((resolve) => { waiting.resolve = resolve; });
      waiting.timer = schedule(() => endRetryWait(), retryDelay);
      retryDelay = Math.min(retryDelay * 2, LAST_RETRY_MS);
      retry = waiting;
    }
    return retry.over;
  }

  function endRetryWait() {
    const waiting = retry;
    retry = null;
    waiting?.resolve();
  }

  function retryNow() {
    retryDelay = FIRST_RETRY_MS;
    if (retry) cancel(retry.timer);
    endRetryWait();
  }

  watchConnection(retryNow);

  async function openCache() {
    if (!cachesApi) return null;
    if (!cachePromise) {
      cachePromise = cachesApi.open(cacheName).catch(() => {
        cachePromise = null;
        return null;
      });
    }
    return cachePromise;
  }

  async function readManifestBytes() {
    if (!manifestBytesPromise) {
      manifestBytesPromise = (async () => {
        let response;
        try {
          response = await fetchFn(manifestUrl, { cache: "no-cache" });
        } catch {
          manifestBytesPromise = null;
          throw packagedError("unavailable", "Packaged file manifest is unavailable");
        }
        if (!response || !response.ok) {
          manifestBytesPromise = null;
          throw packagedError("unavailable", `Packaged file manifest missing (${response?.status ?? 0})`);
        }
        try {
          return new Uint8Array(await response.arrayBuffer());
        } catch {
          manifestBytesPromise = null;
          throw packagedError("unavailable", "Packaged file manifest is incomplete");
        }
      })();
    }
    return manifestBytesPromise;
  }

  async function loadManifest() {
    if (!manifestPromise) {
      manifestPromise = (async () => {
        const bytes = await readManifestBytes();
        const text = new TextDecoder().decode(bytes);
        const parsed = JSON.parse(text);
        if (!parsed || parsed.schema !== 1 || typeof parsed.files !== "object" || parsed.files === null) {
          throw packagedError("corrupt", "Invalid packaged file manifest");
        }
        return parsed;
      })().catch((error) => {
        manifestPromise = null;
        throw error;
      });
    }
    return manifestPromise;
  }

  async function verifyBytes(bytes, expectedSize, expectedSha256) {
    if (typeof expectedSize === "number" && bytes.byteLength !== expectedSize) {
      return false;
    }
    if (typeof expectedSha256 === "string" && expectedSha256.length > 0) {
      const actual = await digestHex(bytes);
      if (actual !== expectedSha256.toLowerCase()) return false;
    }
    return true;
  }

  async function fetchAndCache(entryUrl, path, expectedSize, expectedSha256, priority) {
    const key = expectedSha256 || entryUrl;
    const existing = inFlight.get(key);
    if (existing) return existing;

    const task = (async () => {
      const init = { cache: "no-store" };
      if (priority) init.priority = priority;
      let response;
      try {
        response = await fetchFn(entryUrl, init);
      } catch {
        throw packagedError("unavailable", `Could not fetch ${path}`);
      }
      if (!response || !response.ok) {
        throw packagedError(response?.status === 404 ? "missing" : "unavailable", `Failed to fetch ${path}: ${response?.status ?? 0}`);
      }
      let bytes;
      try {
        bytes = new Uint8Array(await response.arrayBuffer());
      } catch {
        throw packagedError("unavailable", `Could not read all of ${path}`);
      }
      if (bytes.byteLength < expectedSize) throw packagedError("unavailable", `Could not read all of ${path}`);
      if (!(await verifyBytes(bytes, expectedSize, expectedSha256))) {
        throw packagedError("corrupt", `Packaged file verification failed for ${path}`);
      }
      retryDelay = FIRST_RETRY_MS;
      const cache = cacheWritesFailed ? null : await openCache();
      if (cache) {
        try {
          await cache.put(entryUrl, new Response(bytes, {
            status: 200,
            headers: { "Content-Type": contentTypeFor(path) },
          }));
        } catch {
          cacheWritesFailed = true;
          backgroundQueue = [];
        }
      }
      return bytes;
    })().finally(() => {
      inFlight.delete(key);
    });

    inFlight.set(key, task);
    return task;
  }

  async function readFromCacheOrNetwork(path, expectedSize, expectedSha256, priority) {
    const entryUrl = new URL(path, baseUrl).href;
    const cache = await openCache();
    if (cache) {
      const cached = await cache.match(entryUrl);
      if (cached) {
        const bytes = new Uint8Array(await cached.arrayBuffer());
        if (await verifyBytes(bytes, expectedSize, expectedSha256)) {
          return bytes;
        }
        try {
          await cache.delete(entryUrl);
        } catch {}
      }
    }
    return fetchAndCache(entryUrl, path, expectedSize, expectedSha256, priority);
  }

  function finishBackgroundWaiters() {
    if (activeBackground === 0 && backgroundQueue.length === 0) {
      backgroundRunning = false;
      const waiters = backgroundWaiters;
      backgroundWaiters = [];
      for (const resolve of waiters) resolve();
    }
  }

  function pumpBackground() {
    if (!backgroundRunning || activeDemand > 0) return;
    if (cacheWritesFailed) {
      backgroundQueue = [];
      finishBackgroundWaiters();
      return;
    }
    while (activeBackground < concurrency && backgroundQueue.length > 0 && activeDemand === 0 && !cacheWritesFailed) {
      const entry = backgroundQueue.shift();
      activeBackground += 1;
      scheduleBackground(async () => {
        try {
          if (cacheWritesFailed) return;
          const cache = await openCache();
          if (!cache || cacheWritesFailed) {
            cacheWritesFailed = true;
            backgroundQueue = [];
            return;
          }
          const entryUrl = new URL(entry.path, baseUrl).href;
          if (await cache.match(entryUrl)) {
            return;
          }
          await fetchAndCache(entryUrl, entry.path, entry.size, entry.sha256, "low");
        } catch (error) {
          if (error.code === "unavailable") {
            backgroundQueue.unshift(entry);
            await waitBeforeRetry();
          }
        } finally {
          activeBackground -= 1;
          if (!cacheWritesFailed && backgroundQueue.length > 0 && activeDemand === 0) {
            pumpBackground();
          } else {
            finishBackgroundWaiters();
          }
        }
      });
    }
    finishBackgroundWaiters();
  }

  return {
    cacheName,

    readManifestBytes,

    async readPath(path, expectedSize, expectedSha256) {
      activeDemand += 1;
      try {
        backgroundQueue = backgroundQueue.filter((item) => item.path !== path);
        return await readFromCacheOrNetwork(path, expectedSize, expectedSha256, "high");
      } finally {
        activeDemand -= 1;
        if (activeDemand === 0 && backgroundRunning && backgroundQueue.length > 0) {
          pumpBackground();
        }
      }
    },

    async read(name) {
      const manifest = await loadManifest();
      const entry = manifest.files[name];
      if (!entry) {
        throw packagedError("missing", `Unknown packaged file: ${name}`);
      }
      return this.readPath(entry.path, entry.size, entry.sha256);
    },

    waitBeforeRetry,

    retryNow,

    startBackground(first = []) {
      if (backgroundStarted || !cachesApi || cacheWritesFailed) return;
      backgroundStarted = true;
      scheduleBackground(async () => {
        const cache = await openCache();
        if (!cache || cacheWritesFailed) return;
        let manifest;
        while (!manifest) {
          try {
            manifest = await loadManifest();
          } catch (error) {
            if (error.code !== "unavailable") return;
            await waitBeforeRetry();
          }
        }
        const entries = new Set([...first.map((name) => manifest.files[name]).filter(Boolean), ...Object.values(manifest.files)]);
        if (entries.size === 0 || cacheWritesFailed) return;
        backgroundQueue = [...entries];
        backgroundRunning = true;
        pumpBackground();
      });
    },

    whenBackgroundIdle() {
      if (!backgroundRunning && backgroundQueue.length === 0 && activeBackground === 0) {
        return Promise.resolve();
      }
      return new Promise((resolve) => backgroundWaiters.push(resolve));
    },
  };
}
