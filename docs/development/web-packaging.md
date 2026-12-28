# Static web / PWA packaging

[Developer guide](README.md) · [Web development](web.md)

The web client needs only static hosting: no Node or Rust server and no bundler.
The package adds installation metadata and an offline service worker, and works
unchanged at a domain root or a subpath such as `/capycanvas/`. The
[release workflow](releasing.md) attaches the package to each release as a ZIP.
`editor.capycanvas.art` runs the latest release and `beta.capycanvas.art` runs
`main`: the **Deploy editor** and **Deploy beta** workflows in
[capycanvas-release](https://github.com/capyatelier/capycanvas-release) build a
release tag or any ref, `main` by default, with that repository's license and
package checks, and its `release/cloudflare/deploy.mjs` publishes them.

## Build

Use Rust with the Wasm target, Node.js 22 or newer, Python 3, Bash, and these tools:

```bash
rustup target add wasm32-unknown-unknown
rustup component add rust-docs
cargo install wasm-bindgen-cli --version 0.2.128 --locked
cargo install cargo-about --version 0.9.2 --features cli --locked
cargo install resvg --version 0.48.1 --locked

node apps/layer-web-gpu/package.mjs
```

Run from the repository root. `wasm-bindgen` must match `Cargo.lock`. Tools are
found on `PATH` or in Cargo's bin directory; `LAYER_WASM_BINDGEN`,
`LAYER_CARGO_ABOUT` and `LAYER_RESVG` override them. No GPU is needed. Dependency
downloads and license harvesting can need the network.

The build:

1. Compiles only `layer-web-gpu` with `--locked` and the `web-release` profile
   (ThinLTO), through the same `build.sh` as the development launcher. Debug
   data is off and source prefixes are remapped so panic strings carry no
   build-machine paths.
2. Copies every runtime module (`start.js`, the workers, `gpu.js` and the
   wasm-bindgen glue) and renders the favicon and 180/192/512 px installation
   icons from the shared capybara SVG.
   The Apple 180 px icon is opaque and full-bleed because iPadOS applies its own
   corner mask.
3. Fingerprints every runtime asset with the first 20 hex digits of its
   SHA-256 (`assets/start.<sha>.js`, `assets/pkg/layer_web_gpu_bg.<sha>.wasm`, and so on).
   Dependencies are renamed first, so a rewritten file's name covers its final
   bytes and dependency URLs. Identical rebuilds keep identical URLs.
4. Includes project and branding licenses, original notices for the Wasm
   dependency graph and the Rust toolchain's copyright notice. Placeholder
   licenses fail the build. The Android, Apple, Linux and Web packagers share
   `tools/build/about.toml`.
5. Writes a relative-scope manifest per language from
   `apps/layer-web-gpu/manifest.webmanifest`, a service worker whose cache version is
   derived from the whole package, an integrity-checked precache list and a
   `.nojekyll` marker.

The source HTML supplies the editor’s description, social preview, site name and
canonical URL at `https://editor.capycanvas.art/`. Packaging preserves this
metadata; the marketing site at `https://capycanvas.art/` has its own canonical.

The packager follows the module graph as the browser does: relative static,
side-effect and dynamic imports, and `new URL(…, import.meta.url)` workers and
Wasm. Adding a module, worker or import needs no packager change. The build
fails, rather than shipping a page that cannot start, when a module references
a missing file, modules import each other in a cycle (content hashes cannot name
each other), `index.html` references an unpublished file, or an `index.html`
insertion point changes. Paths computed at runtime cannot be followed.

Output is `dist/capycanvas/`; it and the intermediates in `target/` are ignored. A rebuild replaces only a directory carrying
the `.capy-package` marker, and a failed build keeps the last good package. The
toolchain notice accounts for most of the uncompressed size; it holds notices,
not toolchain source or binaries.

## Preview and test

Unit fixtures use a small synthetic module graph; an independent resolver also
checks the real runtime modules and worker URLs.

```bash
# Serve the package, not the source tree. This does not rebuild it.
python3 -m http.server 4173 --bind 127.0.0.1 --directory dist/capycanvas

# Packager unit tests: hashing, cache boundaries, failures.
node --test apps/layer-web-gpu/package.test.mjs

# Real Chrome, WebGPU and the service worker; --prebuilt reuses dist/capycanvas.
node apps/layer-web-gpu/smoke/package-smoke.mjs --prebuilt
```

The package smoke serves the build in headed Chromium and checks that the app
starts under the package worker, starts again offline, picks up a release with
changed JS on the next launch through the same `./sw.js`, and then starts that
release offline, with no console errors. Earlier releases installed the same
worker at the same URL, so an installed copy updates the same way.
The tests never install an OS app, touch an existing browser profile or deploy.
OS installation UI, mobile browsers and real storage eviction need device testing.

## Runtime requirements

Serve over HTTPS (or localhost), with JavaScript module MIME types and
`application/wasm` for `.wasm`. Drawing needs WebGPU on a hardware adapter; the
package cannot enable it. The client uses no shared-memory threads, so it needs
no cross-origin isolation headers.

The app draws its whole interface with WebGPU. When the secure context, the
WebGPU API, an adapter or a device is missing, the launch screen keeps the app
icon and shows one platform-specific message. There is no CPU renderer. It never
blocks a browser by name; browser and platform hints only choose which help to show.

While the page loads, the launch screen shows a thin bar below the icon, drawn
like a slider trough. It fills by bytes while the Wasm downloads (the identity
`Content-Length`, else the uncompressed size the package records as
`data-wasm-bytes` on `#launch`), eases through compilation, and continues in the
launch cover until the first frame; `start.js` wraps the response body in a
counting stream so streaming compilation stays on. `start` resolves once the
first UI frame is presented, and the page removes its launch screen then, so no
blank frame separates the two. A page that never becomes visible keeps its
launch screen.

Troubleshooting a user's GPU report:

- On Linux Chromium, relaunching with `--use-angle=vulkan` often enables WebGPU;
  `chrome://gpu` should then show **Display Type: ANGLE_VULKAN**.
- `chrome://gpu` showing OpenGL enabled and Vulkan disabled does not rule out
  hardware WebGPU, which can run on Vulkan while the compositor uses OpenGL.
  Check the WebGPU status and whether the app starts.
- There is no WebGL2 fallback: the material brush reads a storage buffer in its
  fragment shader, which WebGL2 lacks. WebGPU compatibility mode is also
  unusable: wgpu does not request it, and the brush blends its color attachments
  differently, which that mode forbids.

## Hosting and updates

- Serve only fingerprinted `assets/**` and `packaged/**` with
  `Cache-Control: public, max-age=31536000, immutable`. Keep `index.html`,
  `sw.js`, `manifest.webmanifest`, `apple-touch-icon.png` and the license pages
  at stable URLs with revalidation (`Cache-Control: no-cache` where the host
  allows). Never apply immutable caching to the whole site.
- Answer conditional requests with `ETag` or `Last-Modified`. Installing a
  release revalidates every file, so the browser downloads only changed files.
- Publish the complete package together, including `.nojekyll`, preferably
  atomically. During a non-atomic rollout, keep the previous hashed assets so
  HTML already in flight can load. Do not hardcode a `CNAME` or edit the precache
  list after building.
- `apple-touch-icon.png` is a root alias for Apple's conventional lookup. An
  already-installed Home Screen icon may need to be removed and added again.

After the first online visit, the worker precaches the package except `packaged/`;
this also applies to ordinary tabs, not only installed PWAs. The page downloads the
fonts and credits in `packaged/` in the background after its first frame and keeps
them in a cache that all releases share. Navigations to `/` and
`index.html` fetch HTML with `cache: "no-cache"`. A network error, a non-HTML or
error response, or a five-second timeout falls back to the active worker's
complete package, and network HTML never replaces that fallback. Hashed assets
come from the current or retained caches by exact URL, otherwise from the
network, so new HTML can load before its worker finishes installing. Only a
successful, integrity-checked precache publishes a new offline release.

New workers call `skipWaiting()` and claim clients but never reload an open
editor; its code and drawing stay until the user refreshes. Old caches stay
available to open tabs and are deleted on a cold navigation with no other
clients in scope. Registration uses `updateViaCache: "none"`. The worker never
caches unknown URLs, non-GET requests or user data, and never clears the
separate storage that holds recovery checkpoints and preferences. Offline
availability is not drawing recovery. The app asks the browser to keep its
storage once when its recovery store opens, and keeps the exit warning while a
changed drawing is not yet in its recovery copy; see [Web](web.md#browser-storage).
Storage the browser has not agreed to keep can still be cleared, so saved project
files remain the durable copy.

`./apps/layer-web-gpu/run.sh` registers no worker. Use different origins, such as
ports 4174 and 4173, for development and package previews, so an installed
worker never serves an old package over development files.

## References

- [wasm-bindgen: deployment without a bundler](https://wasm-bindgen.github.io/wasm-bindgen/reference/deployment.html)
- [PWA installation requirements](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps/Guides/Making_PWAs_installable)
- [Service-worker lifecycle](https://web.dev/articles/service-worker-lifecycle)
- [HTTP cache busting](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/Caching#cache_busting)
- [Chrome: WebGPU troubleshooting](https://developer.chrome.com/docs/web-platform/webgpu/troubleshooting-tips)
- [WebGPU compatibility mode](https://github.com/gpuweb/gpuweb/blob/main/proposals/compatibility-mode.md)
