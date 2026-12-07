import init, {configure_store_transport, start} from "./pkg/layer_web_gpu.js";
import {createStoreWorker} from "./store-worker-client.js";
import {createWorkspaceClient} from "./workspace-store.js";
import {gpuEnvironment} from "./gpu.js";

function unsupportedNotice() {
  const {system, browser} = gpuEnvironment(navigator);
  if (!isSecureContext) return "Open Capy Canvas from a secure https:// link.";
  if (system === "ios") return "Update iOS or iPadOS to 26 or later, then reopen this page in Safari.";
  if (system === "android") return "Update Chrome and Android, then reopen this page in Chrome.";
  if (system === "linux" && browser === "chromium") return "Google Chrome on Linux doesn’t support WebGPU with Vulkan on your graphics card yet.";
  return "This browser doesn’t support WebGPU yet.";
}

const workspaces = createWorkspaceClient(new URL("./workspace-worker.js", import.meta.url), {preload: true});
const sessions = createStoreWorker(() => {});
await init();
configure_store_transport(sessions, () => {});
try {
  await start(new URL("./pkg/layer_web_gpu.js", import.meta.url).href, workspaces);
  await new Promise(requestAnimationFrame);
  document.getElementById("launch").remove();
} catch (error) {
  console.warn(error);
  document.getElementById("launch-notice").textContent = unsupportedNotice();
}
