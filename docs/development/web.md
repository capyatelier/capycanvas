# Web development

[Developer guide](README.md) · [Platform integration](../platforms/README.md)

The browser client is the ctk GPU UI: Rust compiled to WebAssembly draws the
interface and the canvas with WebGPU, through `crates/ctk-web` and
`apps/layer-web-gpu`. The finished app is static files and can be packaged as an
installable, offline PWA ([Web packaging](web-packaging.md)).

Canvas presentation uses the shared presenter's copied retention
(`TargetRetention::Copied`). The presenter repaints a pen update's damage in its own
retained image and copies that image to the browser's transient canvas texture in
the same submission, so a pen update doesn't repaint the whole viewport and nothing
depends on browser swapchain retention. A frame that repaints everything, such as a
camera change, draws straight into the canvas texture. Reconfiguration invalidates
presentation history; a change in size or format replaces the retained image.
`GPUCanvasConfiguration.usage` includes render attachment and copy destination,
following the [WebGPU canvas contract](https://gpuweb.github.io/types/interfaces/GPUCanvasConfiguration.html).
No canvas pixels are read or copied through JavaScript.

## Prerequisites

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
```

The CLI version must match `wasm-bindgen` in `Cargo.lock`. The browser must expose hardware WebGPU on
the device under test. Browser tests also need Node.js 22 or newer and Chrome or
Chromium.

## Build and run


`./apps/layer-web-gpu/run.sh` builds the ctk app into `apps/layer-web-gpu/site`
and serves it at `http://127.0.0.1:4174` (`LAYER_WEB_GPU_PORT`,
`LAYER_WEB_GPU_SITE`). Development runs from `run.sh` have the brush
pictures and the interface font as packaged files, but not the fonts for text,
`credits.json` and `models/selection.bin`; run `node apps/layer-web-gpu/package.mjs`
and serve `dist/capycanvas` ([Web packaging](web-packaging.md)) when testing them.
The page calls `start` with its glue URL so Workers can
instantiate the same module: byte jobs run on `ctk-web` worker lanes, and
workspaces use its `workspace-store.js` on `workspace-worker.js`. The page hands
`store-worker.js` to `configure_store_transport`; `layer_host::browser_recovery`
keeps the recovery copies in OPFS `capy-session-store` (`windows/<key>`,
`drawings/<key>`), as the shipped web app did, and imports its released
`capy-session-restart` copies once.
`node apps/layer-web-gpu/smoke/leave-smoke.mjs` checks that storage is requested
once, that leaving warns only while a stroke is not yet in the recovery copy, and that
a listed drawing whose published checkpoint is gone reopens without a notice;
`node apps/layer-web-gpu/smoke/recovery-smoke.mjs` seeds two closed windows of
released 1.0.15 recovery copies and checks that one tab adopts and restores both, a
second tab adopts none, both restore again after a relaunch, a saved drawing closes
without a question and keeps its undo, an unsaved one asks and its discarded work is kept,
and neither comes back (`--site=DIR` reuses a built site);
`node apps/layer-web-gpu/smoke/gallery-save-smoke.mjs` checks that leaving a new drawing for the gallery writes no file, that each of two tabs lists and saves only its own unsaved drawing, that a saved one has its name and undo after a reload, and that saving makes a removed file again;
`node apps/layer-web-gpu/smoke/gallery-open-smoke.mjs` (`--site=DIR` reuses a built site) opens a starter painting cold and warm and checks that every frame after the preview lands stays within a few levels of the canvas, so the hand-over shows no wash;
`node apps/layer-web-gpu/smoke/launch-view-smoke.mjs` (`--site=DIR` reuses a built site) checks that the canvas and the gallery are saved as the last view, that reloading from the gallery paints the splash in the gallery colours and shows no canvas frame, and that reloading from a drawing reopens it;
`node apps/layer-web-gpu/smoke/canvas-smoke.mjs` draws one stroke in headed
Chromium and checks that a worker encoded its tiles, that Transform shows it
at 50% zoom, opens on it and applies a flip, and that dropped textures are destroyed;
`node apps/layer-web-gpu/smoke/watercolor-shader-smoke.mjs` validates the composed Watercolor WGSL module at 4 px and 8 px in WebGPU/Tint;
`cargo test -p layer-render-wgpu --lib wgsl_parenthesizes` checks every renderer WGSL file for shifts and bitwise operators that browsers require in parentheses and native wgpu accepts without;
`node apps/layer-web-gpu/smoke/watercolor-wet-flow-smoke.mjs` (`--site=DIR` reuses a built site) lifts a moving Watercolor stroke and checks that wet flow keeps scheduling frames and presenting without cursor input;
`node apps/layer-web-gpu/smoke/fill-smoke.mjs` (`--site=DIR` reuses a built site) fills, undoes and fills again and checks that each fill appears while the pointer stays still;
`node apps/layer-web-gpu/smoke/menu-smoke.mjs` opens the File menu by press and
closes it with Escape, a press on its owner and a press outside, and checks that
the UI presents each change;
`node apps/layer-web-gpu/smoke/svg-export-smoke.mjs` (`--site=DIR` reuses a built site) draws a stroke, exports SVG through File → Export… and checks the saved SVG markup, embedded PNG and `capy-export` worker;
`node apps/layer-web-gpu/smoke/pen-cursor-smoke.mjs` checks that a pen shows the same arrow over the header that the mouse does;
`node apps/layer-web-gpu/smoke/modifier-hold-smoke.mjs` checks with other and Apple keyboards that holding Alt samples colour and Alt+Space zooms out until released;
`node apps/layer-web-gpu/smoke/language-smoke.mjs` (`--site=DIR` reuses a built site) checks that the Language menu draws each endonym from the bundled fonts and that choosing Japanese, Thai and English relabels the UI without a reload;
`node apps/layer-web-gpu/smoke/nogpu-smoke.mjs` loads the page with WebGPU missing,
without an adapter or device, on iOS, Android, Linux Chrome, another browser and
an insecure address, and with Wasm compilation failing, and checks that the app
icon and one message show in light and dark with no console errors beyond the
failure it injected;
`node apps/layer-web-gpu/smoke/package-smoke.mjs` runs the release package (see [packaging](web-packaging.md#preview-and-test));
`node apps/layer-web-gpu/smoke/splash-smoke.mjs` loads the page with a saved theme
hint and a system theme that disagree, and with no hint, in headed Chromium
(`--site=DIR` reuses a built site), and checks that the static splash shows the
launch cover's colours, that it hands over to the app with no frame showing neither, and that the app writes the `capy-theme-hint` key;
`node apps/layer-web-gpu/smoke/launch-progress-smoke.mjs` loads the page on a
throttled network with an identity and a gzip Wasm, and again from the browser
cache, and checks that the splash bar appears, rises monotonically through the
download and compile segments, and that the page hands off only after the app has
presented a frame; `node --test apps/layer-web-gpu/launch-progress.test.mjs` covers its progress model and the launch cover colours of the page's first frame;
`node crates/ctk-web/smoke/teardown.mjs` checks that a ctk web app launches in
Chromium and with Safari's resize observer, which lacks device-pixel boxes, and
that closing it detaches its canvases and listeners before teardown finishes;
`node crates/ctk-web/smoke/services.mjs` checks the browser file, clipboard and
launch-queue services.

### Browser storage

Live tiles and recovery share the Rust session store. One storage worker owns
OPFS sync access handles; shared Rust publishes pack locations through checksummed
head slots. Web Locks protect drawings and window membership, so two open tabs
never claim the same window. A tab adopts every saved window no open tab holds.
The store asks the browser once to keep the site's storage and logs the answer;
while a changed drawing's latest state is not yet in its recovery copy, the owner's
unsaved-work fact keeps a `beforeunload` leave warning installed.
Released IndexedDB copies remain unchanged after import;
[session recovery](../internals/session-recovery.md) describes the contract.
Browsers may clear site storage under storage pressure, and Safari after seven
days without a visit unless the app is installed.

## Tests

Pure unit tests need no browser or GPU:

```bash
node --test apps/layer-web-gpu/{package,packaged-files,gpu,file-handles,store-sources,store-worker-client,workspace-client}.test.mjs
```

These run headless Chrome without WebGPU, each with its own disposable profile:
the released IndexedDB reader against the frozen 1.0.15 writer, and OPFS worker
scheduling and checksums.

```bash
node apps/layer-web-gpu/restart-store.test.mjs
node apps/layer-web-gpu/store-worker.test.mjs
```

The smokes above need hardware WebGPU in headed Chromium; `tools/cdp.mjs` runs it on its own headless Mutter on a `tools/gpu-pick` GPU, with a scratch home, and refuses the session's display. `python3
tools/compat/run.py web` checks the released workspace stores through the app's
Wasm module without a GPU.

## Troubleshooting

- **No WebGPU in headless Chrome.** Headless Chrome on this workstation finds no
  WebGPU adapter, so the app keeps its launch screen. Run the smokes headed, the
  default; `--headless` is for machines whose headless Chrome has an adapter.
- **Comparing captures.** Chrome can embed a different transfer curve
  even with `--force-color-profile=srgb`; convert each PNG's embedded profile to
  sRGB before comparing pixels. The [visual tools](../../tools/visual/README.md)
  do this.
