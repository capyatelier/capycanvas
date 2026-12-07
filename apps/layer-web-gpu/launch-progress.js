export const COMPILE_MS_PER_MB = 60;
const CEILING = 0.98;
const SETTLE_MS = 90;

export function compileFraction(elapsedMs, estimateMs) {
  return CEILING * (1 - Math.exp((-3 * elapsedMs) / estimateMs));
}

export function launchSegments(style) {
  const read = (name) => Number.parseFloat(style.getPropertyValue(name));
  return {download: read("--launch-download-end"), wasm: read("--launch-wasm-end")};
}

export function wasmTotal(response, manifestBytes) {
  const length = Number(response.headers.get("content-length"));
  const identity = (response.headers.get("content-encoding") ?? "identity") === "identity";
  return identity && length > 0 ? length : manifestBytes;
}

export function createLaunchProgress({element, segments, estimateMs, now = () => performance.now(), request = requestAnimationFrame, cancel = cancelAnimationFrame}) {
  let target = 0, shown = 0, compilingSince = null, previous = null, frame = 0, finished = false;
  const paint = () => element.style.setProperty("--launch-progress", shown.toFixed(4));
  const raise = (value) => { target = Math.max(target, Math.min(value, segments.wasm)); };
  const tick = (time) => {
    frame = 0;
    if (compilingSince !== null) raise(segments.download + (segments.wasm - segments.download) * compileFraction(time - compilingSince, estimateMs));
    const step = 1 - Math.exp(-Math.max(0, time - previous) / SETTLE_MS);
    previous = time;
    shown += (target - shown) * step;
    paint();
    if (!finished) frame = request(tick);
  };
  const start = () => {
    previous ??= now();
    if (!frame && !finished) frame = request(tick);
  };
  paint();
  return {
    received(bytes, total) {
      if (total > 0) raise(segments.download * Math.min(bytes / total, 1));
      start();
    },
    compiling() {
      compilingSince ??= now();
      raise(segments.download);
      start();
    },
    finish() {
      finished = true;
      cancel(frame);
      target = shown = segments.wasm;
      paint();
    },
    get value() { return shown; },
  };
}

export function countedWasm(response, onBytes, onEnd) {
  const reader = response.body.getReader();
  let received = 0;
  const body = new ReadableStream({
    async pull(controller) {
      const {done, value} = await reader.read();
      if (done) {
        controller.close();
        onEnd();
        return;
      }
      received += value.byteLength;
      onBytes(received);
      controller.enqueue(value);
    },
    cancel: (reason) => reader.cancel(reason),
  });
  return new Response(body, {headers: {"content-type": "application/wasm"}});
}
