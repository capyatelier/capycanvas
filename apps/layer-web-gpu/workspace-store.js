// IndexedDB transport only. The synchronous Wasm reducer owns validation,
// fencing, counters, receipts, names, migration and retention policy.
const ownerLock = "capy-workspace-owner:";
const maxPackageBytes = 128 * 1024 * 1024;
export async function readImportPayload(file) {
  if (file == null) return undefined;
  if (file.size > maxPackageBytes) {
    throw JSON.stringify({ kind: "invalid_data", message: "The package exceeds the supported size." });
  }
  const buffer = await file.arrayBuffer();
  if (buffer.byteLength > maxPackageBytes) {
    throw JSON.stringify({ kind: "invalid_data", message: "The package exceeds the supported size." });
  }
  return new Uint8Array(buffer);
}
export function createWorkspaceStore(reduce, { name = "capycanvas.workspaces", indexedDB = globalThis.indexedDB, decode = false } = {}) {
  let database, opening, signals, versionChecked = false;
  const signalChannel = () => signals ||= typeof BroadcastChannel === "function" ? new BroadcastChannel("capy-workspace-signals") : null;
  async function liveOwners() {
    const at = Date.now(), { held = [], pending = [] } = await navigator.locks.query();
    return [[...held, ...pending].flatMap(({ name, mode }) => mode === "exclusive" && name?.startsWith(ownerLock) ? [name.slice(ownerLock.length)] : []), at];
  }
  const error = e => JSON.stringify({ kind: e?.name === "QuotaExceededError" ? "storage_full" :
    e?.name === "VersionError" ? "unsupported_schema" : "unavailable", message: e?.message || String(e) });
  function open() {
    if (database) return Promise.resolve(database);
    if (opening) return opening;
    opening = new Promise((resolve, reject) => {
      let request;
      try { request = indexedDB.open(name, 1); } catch (e) { reject(error(e)); return; }
      request.onupgradeneeded = () => { request.result.createObjectStore("workspace", { keyPath: "id" }); };
      request.onblocked = () => reject(error(new Error("Close older CapyCanvas tabs to finish opening workspace storage.")));
      request.onerror = () => reject(error(request.error));
      request.onsuccess = () => {
        const connection = request.result; database = connection;
        connection.onversionchange = () => { connection.close(); if (database === connection) database = null; };
        connection.onclose = () => { if (database === connection) database = null; };
        resolve(connection);
      };
    }).finally(() => { opening = null; });
    return opening;
  }
  const readOnly = new Set(["editing", "tools", "list", "load", "item", "revision", "versions", "receipt", "binding", "pending", "pending_ops", "reopen", "switcher", "workspace_order"]);
  async function transaction(request, pending = false, withoutCopies = false, bytes = undefined) {
    const db = await open(), command = JSON.parse(request), [live, liveAt] = await liveOwners();
    return new Promise((resolve, reject) => {
      let tx, response, refused, failure;
      const protect = !withoutCopies && (!versionChecked || ["reopen","adopted","set_aside"].includes(command.type));
      const readonly = !protect && !pending && readOnly.has(command.type);
      try {
        tx = db.transaction("workspace", readonly ? "readonly" : "readwrite", { durability: "strict" });
        const store = tx.objectStore("workspace"), read = store.get("database");
        const marker = protect ? store.get("version") : null, unreadable = protect ? store.get("unreadable") : null;
        const copies = command.type === "set_aside" ? store.getAll(IDBKeyRange.bound("snapshot:", "snapshot:\uffff")) : null;
        (copies || unreadable || read).onsuccess = () => {
          try {
            const result = reduce(read.result?.snapshot, request, pending, Date.now(), live, liveAt,
              protect ? {marker:marker.result?.value,unreadable:unreadable.result?.snapshot,copies:copies?.result ?? []} : undefined,
              decode, bytes);
            response = result.response;
            refused = result.refused;
            if (protect) {
              const plan = result.compatibility;
              if (!plan) throw new Error("Workspace version protection did not complete.");
              for (const copy of plan.copies) store.put(copy);
              for (const id of plan.remove) store.delete(id);
              store.put({id:"version",value:plan.marker});
            }
            if (result.snapshot != null) store.put({ id: "database", snapshot: result.snapshot });
          } catch (e) { failure = typeof e === "string" ? e : error(e); tx.abort(); }
        };
        tx.oncomplete = () => {
          if (protect || withoutCopies) versionChecked = true;
          if (refused != null) { reject(refused); return; }
          if (!pending && command.type === "release") signalChannel()?.postMessage({ type: "released", id: command.id, owner: command.owner, fence: Number(command.fence) });
          resolve(response);
        };
        tx.onabort = () => {
          const reason = failure || error(tx.error || new Error("The workspace transaction was interrupted. Your changes have been kept."));
          if (protect && command.type !== "set_aside" && JSON.parse(reason).kind === "storage_full") transaction(request, pending, true, bytes).then(resolve, reject);
          else reject(reason);
        };
        tx.onerror = () => {};
      } catch (e) { reject(error(e)); }
    });
  }
  return {
    async execute(request, file) {
      const header = typeof request === "string" ? request : request.header;
      const source = file ?? (typeof request === "string" ? undefined : request.file);
      const payload = source != null ? await readImportPayload(source) : undefined;
      const command = JSON.parse(header);
      if (command.type === "commit" || command.type === "apply_op") await transaction(header, true);
      return transaction(header, false, false, payload);
    },
    close() { signals?.close(); signals = null; database?.close(); database = null; },
  };
}

// Keep validation/serialization of retained history off the editor thread too.
// The worker uses the same Wasm policy and the same IndexedDB adapter as tests.
export function createWorkspaceClient(url, { onSettled = () => {}, module, preload = false } = {}) {
  let worker, sequence = 0, failed;
  const pending = new Map();
  function start() {
    worker = new Worker(url, {type:"module", name:"workspace-storage"}); failed = null;
    worker.onmessage = ({data}) => { const p = pending.get(data.id); if (!p) return; pending.delete(data.id); data.error ? p.reject(data.error) : p.resolve(data.response); };
    if (module) worker.postMessage({module});
    worker.onerror = e => {
      failed = JSON.stringify({kind:"unavailable",message:e.message || "Workspace storage stopped. Retry to reconnect."});
      for (const p of pending.values()) p.reject(failed); pending.clear(); worker.terminate(); worker = null;
    };
  }
  // Overlap worker instantiation with construction of the editor controls.
  if (module || preload) start();
  return {
    initialize(compiledModule) { module = compiledModule; worker?.postMessage({module}); },
    holdOwner(id) { navigator.locks.request(ownerLock + id, () => new Promise(() => {})).catch(() => {}); },
    observeOwner(id, signal) { return navigator.locks.request(ownerLock + id, { mode: "shared", signal }, () => {}); },
    execute(request) {
      return new Promise((resolve,reject) => {
        try {
          const isReopen = typeof request === "string" && JSON.parse(request).type === "reopen";
          if (failed && !isReopen) { reject(failed); return; }
          if (!worker) start();
          const id = ++sequence; pending.set(id,{resolve,reject});
          if (request && typeof request === "object" && request.file != null) {
            worker.postMessage({id, request: request.header, file: request.file});
          } else {
            worker.postMessage({id, request});
          }
        } catch(e) { reject(JSON.stringify({kind:"unavailable",message:String(e)})); }
      }).finally(onSettled);
    },
  };
}
