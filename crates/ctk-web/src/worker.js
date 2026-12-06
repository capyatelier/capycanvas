let glue;
self.onmessage = async ({data}) => {
  if (data.glue) {
    glue = import(data.glue).then(async bindings => {
      await bindings.default({module_or_path: data.module});
      return bindings;
    });
    return;
  }
  try {
    const output = (await glue).ctk_run_worker_job(data.job, data.input);
    self.postMessage({id: data.id, output}, [output.buffer]);
  } catch (error) {
    self.postMessage({id: data.id, error: String(error?.message ?? error), fatal: typeof error !== "string"});
  }
};
