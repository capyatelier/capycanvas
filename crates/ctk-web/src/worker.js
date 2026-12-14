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
    const bindings = await glue;
    if (data.file) {
      const output = bindings.ctk_run_worker_file_job(data.job, data.input, data.file);
      const transfer = [output.meta.buffer];
      for (const buffer of output.buffers) {
        transfer.push(buffer.buffer);
      }
      self.postMessage({id: data.id, meta: output.meta, buffers: output.buffers}, transfer);
    } else if (data.payload) {
      const output = bindings.ctk_run_worker_transfer_job(data.job, data.input, data.payload);
      self.postMessage({id: data.id, output}, [output.buffer]);
    } else {
      const output = bindings.ctk_run_worker_job(data.job, data.input);
      self.postMessage({id: data.id, output}, [output.buffer]);
    }
  } catch (error) {
    self.postMessage({id: data.id, error: String(error?.message ?? error), fatal: typeof error !== "string"});
  }
};
