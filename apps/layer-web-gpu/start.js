import init, {configure_store_transport, start} from "./pkg/layer_web_gpu.js";
import {createStoreWorker} from "./store-worker-client.js";
import {createWorkspaceClient} from "./workspace-store.js";
import {createPackagedFilesClient} from "./packaged-files.js";
import {gpuEnvironment} from "./gpu.js";
import {COMPILE_MS_PER_MB, countedWasm, createLaunchProgress, launchSegments, wasmTotal} from "./launch-progress.js";

function unsupportedNotice() {
  const {system, browser} = gpuEnvironment(navigator);
  if (!isSecureContext) return "Open Capy Canvas from a secure https:// link.";
  if (system === "ios") return "Update iOS or iPadOS to 26 or later, then reopen this page in Safari.";
  if (system === "android") return "Update Chrome and Android, then reopen this page in Chrome.";
  if (system === "linux" && browser === "chromium") return "Google Chrome on Linux doesn’t support WebGPU with Vulkan on your graphics card yet.";
  return "This browser doesn’t support WebGPU yet.";
}

const launch = document.getElementById("launch");
const workspaces = createWorkspaceClient(new URL("./workspace-worker.js", import.meta.url), {preload: true});
const packagedFiles = createPackagedFilesClient({
  manifestUrl: new URL("./packaged-files.json", import.meta.url).href,
});
packagedFiles.readManifestBytes().catch(() => {});
const sessions = createStoreWorker(() => {});
const launching = launchApp();
navigator.locks?.request(`capycanvas-launch:${new URL("./", document.baseURI)}`, {mode: "shared"}, () => launching.catch(() => {}));
await launching;

async function launchApp() {
  const wasm = await fetch(new URL("./pkg/layer_web_gpu_bg.wasm", import.meta.url));
  if (!wasm.ok) throw new Error(`failed to fetch Wasm: ${wasm.status} ${wasm.statusText}`);
  const total = wasmTotal(wasm, Number(launch.dataset.wasmBytes) || 0);
  const progress = createLaunchProgress({
    element: launch,
    segments: launchSegments(getComputedStyle(document.documentElement)),
    estimateMs: Math.max(total / 1e6, 1) * COMPILE_MS_PER_MB,
  });
  await init({module_or_path: countedWasm(wasm, (bytes) => progress.received(bytes, total), () => progress.compiling())});
  configure_store_transport(sessions, () => {});
  try {
    await start(new URL("./pkg/layer_web_gpu.js", import.meta.url).href, workspaces, packagedFiles);
    await new Promise(requestAnimationFrame);
    progress.finish();
    launch.remove();
  } catch (error) {
    console.warn(error);
    launch.dataset.failed = "";
    document.getElementById("launch-notice").textContent = unsupportedNotice();
  }
}
