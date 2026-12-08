import init, {workspace_database} from "./pkg/layer_web_gpu.js";
import {createWorkspaceStore} from "./workspace-store.js";
let ready;
const store = createWorkspaceStore(workspace_database, { decode: true });
self.onmessage = async ({data}) => {
  if (data.module) { ready = init({module_or_path:data.module}); return; }
  try { await (ready ||= init()); self.postMessage({id:data.id,response:await store.execute(data.request, data.bytes)}); }
  catch(error) { self.postMessage({id:data.id,error:typeof error === "string" ? error : JSON.stringify({kind:"unavailable",message:String(error)})}); }
};
