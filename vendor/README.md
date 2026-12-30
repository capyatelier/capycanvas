# Pinned dependency fixes

Vendor a crate only when a required fix cannot wait for upstream. Every vendored
crate keeps its original licences, its registry archive SHA-256 and the upstream
revision it came from. Each change is a named `.patch` described below. Remove
the vendored copy once an upstream release contains the fix.

## Portable HEIF/HEVC decoding

`rust_h265` 0.1.0 is the published MIT OR Apache-2.0 crate. Its decoder sources,
test fixtures, original licenses and registry provenance are retained. The
application calls it directly; no heif-oxide runtime crate remains. Unused
examples (including the minifb development dependency),
package lockfiles and registry cache markers are omitted.

| Crate | Upstream revision | Registry archive SHA-256 |
| --- | --- | --- |
| [rust_h265](https://github.com/roticv/rust_h265) | `e51348807a685b00343212a77e13d32692954321` | `dde60f5842f27ed06f1d84844cacd93d1a159f606365b30a5594c771e6b4eb17` |

`heif-portable.patch` exposes a bounded still-picture decoder that returns source
YUV and VUI color/chroma metadata. It admits coded dimensions and estimated
picture working memory before allocation, bounds parameter-set syntax, rejects
truncated header reads, and borrows cancellation callbacks at NAL, coding-tree
and filter boundaries. Independently coded stills cannot consume external
reference pictures or silently return an incomplete frame. The HEVC prediction,
transform and filtering algorithms are unchanged.

The application uses its shared BMFF, grid, ICC, geometry and source-storage
pipeline around this API. Its HEVC adapter borrows hvcC parameter sets and builds
Annex B only after memory admission. Grids decode one tile at a time, also on
Wasm. Memory estimates are conservative
admission checks, not a hard allocator quota. Individual in-loop filters remain
synchronous between cancellation checks.

The independent HEIC box writer and four synthetic streams from heif-oxide 0.1.0
remain as a small [test-only extract](heif-test-support/README.md), retaining
both licenses, revision/archive provenance and its picture-handler patch. They
are not a Cargo dependency and are not part of application decoding.

Original migration verification included the upstream suites (128 HEVC and 35
HEIF tests), exact
libde265 YUV comparison of a photographic still, shared source/ICC/grid/alpha
tests, Chrome execution and GTK Open/Import/Paste with an empty codec directory.
HEIC support and its limits are described in the
[portable colour guide](../docs/internals/portable-color.md).

Run the isolated vendor tests with:

```sh
cargo test --offline --release --manifest-path vendor/rust_h265/Cargo.toml --lib
cargo test --locked --offline --release -p layer-color --lib photo::avif_io::hevc_tests
```

## AV1 decoder portability

`rav1d` 1.1.0 is the published BSD-2-Clause crate from
<https://github.com/memorysafety/rav1d>, revision
`782dab2135ea64a057c097088a13eb8ed3cc3320`, registry archive SHA-256
`1932f060d5e7bd49dc9f8b272c1dc5e9ce0ffe141c28be900265d3989b36c9ed`.
The Rust library sources, manifest, license, release notes and registry provenance
are retained. Unused `.asm`/`.S` sources (7.94 MiB), their build implementation,
development CI/configuration files and package lockfiles are omitted.

`rav1d-portable.patch` removes `cc`/`nasm-rs`, defaults to the two Rust bit-depth
features, and makes assembly opt-in fail explicitly in the small build guard.
The `asm` feature name and its aliases remain only to diagnose accidental feature
unification; this snapshot cannot build assembly. The patch records source and
manifest edits; omission of the 91 upstream `.asm`/`.S` files is intentional and
is not repeated as megabytes of deletion text in the patch.
Pointer-sized C integer aliases use the matching Rust primitives.
The native `off_t` and errno values remain from libc; `wasm32-unknown-unknown`
uses an i64 offset and conventional Linux result codes without a libc dependency
or syscalls. The public error enum lets callers match target-correct EAGAIN
without hard-coding Unix errno values. The AV1 decoding algorithm is unchanged.
Both bit-depth features are enabled and default/assembly features disabled by
the application.

The patch also removes unused function-pointer equality derives and an obsolete
pending-task struct, makes three borrowed return lifetimes explicit, and builds
the overlap helper only for debug assertions or tests. This keeps release builds
warning-free without suppressing lints or changing decoding behavior.

`rav1d-ownership.patch` preserves borrowed picture owners when applying grain
and restores packet ownership when user-data attachment fails. Stable shared
references require a `Sync` referent for both thread-safety traits. Isolated
ownership tests cover picture release order, rejected attachment and the trait
bounds. Run the rejection test with debug assertions disabled: the decoder
deliberately aborts on invalid API arguments in debug builds.

`rav1d-disjoint-borrows.patch` registers debug borrows atomically before
creating references, releases registrations after rejected casts, and removes
tests that accessed overlapping Rust borrows. Scratch-buffer wrappers and plane
copies expose their lifetime and exclusivity requirements as unsafe contracts.
Release builds retain the decoder's existing disjoint-row scheduling contract;
the overlap registry exists only with debug assertions.

`rav1d-pointer-provenance.patch` reads collection lengths through raw metadata
without borrowing active pixel elements. Packet wrapping preserves the caller's
raw pointer provenance through final deallocation. Picture unref clears the C
record directly so releasing a picture cannot publish a fresh empty metadata
owner. Focused Miri regressions exercise disjoint array, slice, boxed and aligned
storage, packet release, and repeated picture unref with leak checking enabled.

`rav1d-allocator-identity.patch` permits default allocation without a context
cookie and removes the assertion that allocation/release address comparisons
must agree. [Function-address equality can return false for the same function](https://doc.rust-lang.org/std/ptr/fn.fn_addr_eq.html).
Identified callbacks reuse the context pool; otherwise each picture owns its
pool. Allocation and release remain valid in either case, with no C ABI change.

`rav1d-worker-ownership.patch` removes the context and delayed-grain blanket
thread-trait assertions. Owned plane pointers carry the narrower thread-safety
contract; allocator storage must be exclusive, and callback state must support
release from another thread after context close. The default cookie points to
the pool allocation retained by each picture, so a retained picture can allocate
grain output after its original context closes. Close joins workers after
signalling shutdown and releasing the task lock.

Submission error cleanup releases the output CDF even when frame exit has
already cleared the frame header. Chroma grain duplicates an odd-width luma
edge locally without writing to shared source padding. Fixed decode, recovery,
retained-picture and parallel-grain regressions exercise these paths; small
allocator and chroma-edge tests also run under Miri. The
[fixture manifest](rav1d/src/testdata/README.md) records their provenance and
hashes. These checks cover the executed ownership and edge paths, not every
decoder schedule, allocation failure or external callback. Assembly stays
disabled, and Capy's adapter still requests one decode thread.

## WebP entropy-table admission

`image-webp` is the published 0.2.4 crate, retaining its MIT/Apache licenses.
Registry archive SHA-256:
`525e9ff3e1a4be2fbea1fdf0e98686a6d98b4d8f937e1bf7402245af1909e8c3`.
Upstream: <https://github.com/image-rs/image-webp>.

The original decoder's memory limit applies to metadata but leaves entropy-table
allocations unbounded by that limit. `image-webp-memory.patch` propagates it to
lossless still, animation and compressed-alpha decoding, admits the group vector
before allocation, and accounts retained Huffman tree/table capacities. One
temporary tree is built before its capacity is known; the photo reader reserves
1 MiB for that bounded temporary and small codec state.

The photo adapter separately validates outer/inner frame dimensions and admits
encoded data, full-frame buffers, transform workspaces and source packing bands.
It assigns a quarter of the codec budget to entropy tables. This is explicit
codec admission, not an operating-system process memory limit. Regression:
`cargo test --locked --offline -p layer-color --lib photo::raster_tests`.

## wgpu platform fixes

`wgpu-hal-dx12-pipeline-cache.patch` stores compiled DXC/FXC shader bytecode in
the D3D12 pipeline cache; D3D12 re-validates the bytecode when creating pipelines.
Shader keys hash the generated source, entry point, stage and shader model with
two fixed-prefix deterministic 64-bit hashes. The validation key uses the same
128-bit hash for `wgpu-hal dx12 dxil v2`, the compiler kind (FXC, dynamic DXC or
static DXC), the queried DXC version and commit, the shared compile arguments
and the device's maximum shader model. Cache records are checked for
complete keys, lengths and bytecode, and serialized in key order.
`wgpu-core-dx12-pipeline-cache.patch` enables D3D12 vendor/device cache headers
while retaining the separate backend check.

These are the published `wgpu`, `wgpu-hal` and `wgpu-types` 30.0.1 crates,
upstream revision `40f4a34ebaf56f9a046231f54125ad046239d3f3`. The crate archives'
`.cargo_vcs_info.json` and MIT/Apache licenses are retained. Cargo's generated
cache marker, per-package lockfiles and original unnormalized manifests are
omitted. The workspace lockfile pins all other dependencies.

Registry archive SHA-256 values from the previous workspace lockfile:

| Crate | SHA-256 |
| --- | --- |
| wgpu | `527ccdf43dd5b2e8676eed9984ce00e2bbb0a1b85b70c1969dcb6cd2eb55ab9e` |
| wgpu-hal | `b6b7fb58561a792bc237628ba0792e332de418fefe145f13b5ed8201e6d52f58` |
| wgpu-types | `99dad6f1fbdbbdb4c278a6508b059d44688f5cebddf78d005a46a31340269286` |

`wgpu-dx12-on-demand-command-signatures.patch` creates a Direct3D command
signature on the first indirect call that needs it. Upstream creates three with
every pipeline layout, and Intel drivers compile a shader for each one that sets
root constants. On a Surface Laptop 5 that kept the canvas thread busy for 23 s of
a first launch. A failure is reported when the command encoding ends.

`wgpu-dx12-storage-barriers.patch` honors tracker-requested barriers between
texture accesses that remain in the Direct3D unordered-access state. Write-only
storage dispatches need that barrier just as read/write dispatches do; dropping
it lets a page clear overwrite later vector coverage. Native vector capture and
Merge Down pixel checks cover trimmed crossings across raster pages on WARP.

`wgpu-dx12-intel-dedicated-textures.patch` gives every 2D texture that is copied
into or drawn into its own zeroed memory on Intel Gen9.5 and Gen11 graphics.
Their Direct3D 12 driver reads compression data that an earlier texture left in
reused memory, and blocks of the new texture come out empty. The device list and
both conditions follow Dawn ([1237175](https://crbug.com/1237175),
[484](https://crbug.com/dawn/484)). On such a chip the renderer test
`washes_over_a_photo_change_only_the_pixels_they_reach` fails without the patch.

`wgpu-dx12-tearing-support.patch` offers `Immediate` presentation only when DXGI
answers that it supports tearing. Upstream takes an answered query for a yes, so a
system that answers no still gets a tearing swap chain.

`wgpu-dx12-acquire-timeout.patch` returns `SurfaceError::Timeout` when no frame slot
becomes free in time, as the HAL contract asks. Upstream hands out the next back
buffer anyway, so a stalled display blocks the caller in `Present`.

The Wayland patch exposes `SurfaceColorSpace::PassThrough` and its capability bit,
maps them to `VK_COLOR_SPACE_PASS_THROUGH_EXT`, and rejects the new choice on
backends that cannot provide it. `Auto` behavior is unchanged. The Vulkan mapping
round-trip test includes pass-through. `wgpu-color-passthrough.patch` records every
Wayland source change relative to the published crates.

The ctk Linux host uses this to own an explicit Wayland image description with the
piecewise sRGB curve or an equivalent ICC profile. The driver's legacy sRGB
description is ambiguous and Mutter 50.4 interprets it as gamma 2.2. The
[Vulkan specification](https://docs.vulkan.org/spec/latest/chapters/VK_KHR_surface/wsi.html)
defines pass-through as the way for a Wayland application to own that description.
wgpu still owns swapchain creation, acquisition, synchronization and presentation.

No other platform host enables this path. Do not replace the explicit description
with a compositor-specific gamma adjustment.

`wgpu-metal-float32.patch` corrects the Metal format capabilities independently.
The adapter advertises `FLOAT32_BLENDABLE`, but its `Rgba32Float` format omitted
blending on iPadOS; enabling adapter-specific formats therefore rejected the
SDR composition pipeline on a physical M4 iPad. The format now includes blending,
and R32/RG32/RGBA32 Float filtering/resolve follow the existing device capability
query instead of a macOS-only condition. This agrees with Apple's
[Metal feature tables](https://developer.apple.com/metal/capabilities/), including
the `supports32BitFloatFiltering` qualification for older iPad GPU families.
Devices without that capability still report it unavailable. No texture
precision, publication, rendering or presentation algorithm is changed.

`wgpu-metal-layer-transactions.patch` wraps Metal surface configuration in an
explicit Core Animation transaction with implicit actions disabled. A scope guard
commits after releasing the layer mutex, including on early return or Rust
unwind. Standalone layers need no run loop to commit configuration; attach,
resize, color-format changes and surface recovery use the same path. The managed
display fixture observes the real background layer setter and retains its pixel,
color-tag, resize and saved-document assertions.

`wgpu-metal-view-backed-configuration.patch` extends that transaction fix for
layers backed by UIKit or AppKit views. It recognizes `UIView`/`NSView` delegates
on the layer or its ancestors and synchronously configures those layer properties
and commits their transaction on the main queue. The layer mutex is released
before dispatch and before transaction commit. Rust panics are caught inside the
main-queue callback and resumed on the calling owner, preserving its error
boundary without unwinding through the dispatch C callback. Standalone layers and layers with
non-view delegates configure directly on their calling thread. Drawable acquisition,
pipeline creation and GPU work remain on the render owner; no per-frame main-queue
handoff is added. The Metal-only `dispatch2` dependency uses its synchronous queue
API with the already pinned registry version.

`wgpu-metal-main-thread.patch` prevents Metal surface acquisition on a render
worker from querying an AppKit view or window. The hosting-window helper only
runs on the main thread; the Mac client admits presentation using its existing
main-thread frame scheduler and window visibility notifications. Renderer work
and recovery remain on their serial owner. A delegate-counting unit test checks
that the worker does not send `window` to the layer delegate; native visibility
journeys check suspension and resumed pixels separately.

`wgpu-metal-srgb.patch` records the separate existing Metal surface fix: explicit
sRGB configuration tags the CAMetalLayer with the sRGB color space, rather than
nil (which disables color matching). The Apple application currently requests
Display P3; retain this delta until alternate callers and surface tests are
qualified for removal or upstream supplies the fix.

`wgpu-android-command-memory.patch` resets completed Android Vulkan command pools
at wgpu's existing all-completed boundary. Pools containing more than 128 buffers
are destroyed there; smaller pools reuse buffers and storage for at most 16
nonempty completed cycles before destruction. Replacement buffers are allocated
on demand. These limits bound reuse cycles and buffer count, not retained driver
bytes. Empty resets allocate nothing and do not advance the lifetime.
Unbounded command-buffer or pool retention exhausts Adreno host mappings despite
available RAM. The renderer also submits cold placement previews in bounded tile
batches to limit command storage before a submission completes.

The same patch retains up to 128 Vulkan framebuffers per completed Android
encoder. Entries expire after one unused completed cycle; encoders with larger
sets release the entire set. Permanent attachment-view identities prevent
recycled Vulkan handles from matching retired attachments. The
[Vulkan object lifetime rules](https://docs.vulkan.org/spec/latest/chapters/fundamentals.html#fundamentals-objectmodel-lifetime)
permit destroying referenced objects before an unused referencing object;
object destruction must not access the referenced objects. Cache entries do not
retain textures. Framebuffer retention is independent of command-storage cleanup.
Submission ownership and completion synchronization are unchanged. Other
platforms keep their original pool and framebuffer policies.

`wgpu-android-pool-retirement.patch` transfers reclaimed, already-completed pools
to one worker with one queued and one active pool. Each pool exclusively owns its
handle and registers per-device cleanup debt before transfer. A full or stopped queue,
or failed worker creation, destroys the pool synchronously. The worker starts at
device open. Final device destruction drains the already-completed pools' CPU
cleanup before destroying device objects or releasing the instance/drop guard.
Drawing and pool reset do not wait. The 16-cycle/128-buffer policy stays
the same; the two deferred pools have no known driver byte bound.
The hardware Vulkan ownership tests cover absent/full/disconnected queues and
final-device teardown while pool destruction is still pending. Run them with:

```sh
cargo test --offline --manifest-path vendor/wgpu-hal/Cargo.toml --features vulkan \
  --lib vulkan::pool_retirement::tests \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"'
```

These tests exercise the worker on the desktop. Android compilation and device
motion, memory, idle/resume and teardown journeys still verify the Android path.

`wgpu-qualcomm-buffer-clears.patch` never records `vkCmdFillBuffer` on the
Qualcomm proprietary Vulkan driver (`VK_DRIVER_ID_QUALCOMM_PROPRIETARY`). On an
Adreno 735 with driver 0x802fa01f, fills and copies of one range inside one
submission ran out of order despite transfer barriers, in both directions: a copy
read the bytes from before a preceding fill, and a later fill reached a copy
recorded before it. wgpu's lazy zero initialization and `clear_buffer` then left a
previous allocation's bytes in new buffers. Hal `clear_buffer`, which both use,
instead copies from a 256 KiB buffer zeroed in host-visible coherent memory when
the device opens, in as many regions as the range needs. Other drivers keep fills
and the NVIDIA alignment workaround. The command-recording test runs without a GPU:

```sh
cargo test --offline --manifest-path vendor/wgpu-hal/Cargo.toml --features vulkan \
  --lib vulkan::command::buffer_clear_tests \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"'
```

`wgpu-arm-handle-arguments.patch` passes no textures or samplers to functions on
Arm's proprietary Vulkan driver (`VK_DRIVER_ID_ARM_PROPRIETARY`). On a Mali-G715
with driver r54p3, pipeline creation dereferences null when a shader fetches a
texel from, or queries the levels of, a texture that a function took as an
argument. Each function that takes textures or samplers is instead copied once
for each set of bindings its callers pass. Other drivers compile the original
functions. The tests run without a GPU:

```sh
cargo test --offline --manifest-path vendor/wgpu-hal/Cargo.toml --features vulkan \
  --lib vulkan::handle_arguments::tests \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"'
```

`wgpu-dx12-allocation-report.patch` returns no allocator report when D3D12
suballocation is disabled. Committed resources are absent from the suballocator
report, so reporting its empty allocation list would misrepresent live resources.
This follows the existing wgpu API contract. The object-sampling regression checks
parameter-buffer identity on every backend and exact allocation counts when a
report is available.

`wgpu-instance-identity.patch` makes native wgpu handles equal only when the
same instance owns them. Upstream compares only the registry identifier, and
every instance restarts identifiers, so a device recreated after GPU recovery
compared equal to the retired one. Android kept the retired device's HDR tone
guide, bound its buffer on the new device, and aborted in `create_bind_group`
with `Cannot get non-existent resource`. Ordering and hashing include the owning
instance too. WebGPU handles are unchanged. The `layer-host` test
`a_restarted_gpu_is_never_mistaken_for_the_retired_one` covers the behavior.

`wgpu-surface-submission-admission.patch` serializes native surface configuration
with queue submissions and presentation using the existing command-index lock.
It retires completed command resources before swapchain replacement and releases
the locks before mapping, device-loss and work-done callbacks run. Configuration
errors still deliver pending callbacks. A window-free core regression exercises
concurrent admission and callback resubmission on successful and failed
configuration, including ranked lock checks. Surface teardown releases its lock
before destroying owned resources; pending submissions release their guards in
reverse acquisition order. Android's `frontBufferSurfaceLifecycle` exercises
native surfaces.

`wgpu-surface-handoff.patch` keeps configuration excluded until acquisition has
published its output and until HAL presentation has returned. Duplicate acquire
is rejected before entering HAL. Presentation preparation retains the live
output, then verifies that the same texture is still current before consuming
it. Submission failure releases pending-write, submission and snatch guards
before invoking device-loss callbacks. Presentation and acquisition release
their presentation guards before those callbacks too. Initialization drains
release the tracker lock first, preserving the declared lock order.
Window-free noop-backend tests check the handoffs and callback reentry with
`RUSTFLAGS='--cfg wgpu_validate_locks'` as well as ordinary locks.

`wgpu-completion-snapshot.patch` samples completed fences under the lifetime lock so concurrent polls retire resources and report queue completion from one snapshot.

`wgpu-unlocked-poll-wait.patch` waits for a poll's target submission before taking the snatch lock. Presentation and resource destruction take that lock for writing, so a thread blocked in `Device::poll(Wait)` no longer makes them wait for the GPU. The window-free `presentation_does_not_wait_for_a_poll_that_waits_on_the_gpu` holds a poll inside its fence wait while another thread presents.

`wgpu-next-completion.patch` adds `Device::next_completion`, the oldest submission whose completion has not been processed yet. The renderer's poll owner waits for it without a timeout, so completion callbacks never wait behind later submissions. The renderer's `a_completion_callback_does_not_wait_for_later_unrelated_gpu_work` covers it.

`wgpu-ordered-submission-index.patch` orders `SubmissionIndex` by queue order. The renderer's latest submission keeps the greatest index it has seen, so a submission recorded after a newer one, on another thread or around a completion callback that submits, does not replace it. Every WebGPU submission has index zero, so the last one recorded wins. The renderer's `a_submission_recorded_after_a_newer_one_does_not_replace_it` covers it.

`wgpu-presentation-admission.patch` releases the acquired image when
presentation finds the device invalid or its preparation fails, and checks that
the surface still belongs to the presenting device before consuming the output.
Queue writes release the pending-writes lock before the snatch lock, and traced
surface entry points record without holding the presentation lock. Headless
surface tests cover output replacement during preparation, failed preparation,
submission and presentation, and callback reentry with ranked locks.

Remove each patch when an upstream release supplies its equivalent fix, and
remove these snapshots when no patch remains necessary.

`wgpu-unsafe-boundaries.patch` ties `WriteOnly::from_mut` to its input borrow,
with compile-fail checks for escaping owners and conflicting writes. The D3D12
pipeline stream uses aligned `MaybeUninit` storage and raw copies so padded
descriptors never become initialized byte slices. Its tests read tags and typed
fields without inspecting padding. Vulkan debug labels use checked conversion
with the same first-NUL truncation policy as object names.

The patch also retains the actual DXGI exception-handler registration token in
a device-owned guard, including failed device creation. The callback reads the
pointed-to ANSI or UTF-16 payload, handles short diagnostic prefixes, and contains
panics across the full callback. Metal's main-thread hosting-window query skips
non-view delegates while walking ancestor layers.

Run the lifetime and label regressions from the repository root:

```sh
cargo test --manifest-path vendor/wgpu-types/Cargo.toml --lib write_only::tests
cargo test --manifest-path vendor/wgpu-types/Cargo.toml --doc write_only
cargo test --manifest-path vendor/wgpu-hal/Cargo.toml --features vulkan --lib \
  vulkan::temp_tests --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"'
```

On Windows, run the `dx12::` and `auxil::dxgi::exception::tests` HAL tests
with the `dx12` feature. Metal delegate
journeys need macOS; cross-target checks validate compilation only.

`wgpu-webgpu-async-pipelines.patch` exposes WebGPU-only asynchronous render and
compute pipeline creation. Both immediate and asynchronous APIs use the same
descriptor conversion; the new calls copy descriptor data before returning an
owned promise future and produce an ordinary typed wgpu pipeline only after
success. Rejections retain the pipeline label, reason and browser message.
Native backends and the existing immediate API are unchanged.

The renderer chooses this API in its browser compilation queue, retaining
required-work ordering, error scopes and readiness gates. Native compilation
keeps its existing worker/cache path. This addresses GPU-process display
stalls that merely yielding JavaScript tasks did not resolve.

`wgpu-webgpu-device-features.patch` caches the mapped, immutable `GPUDevice`
feature set when the device is created. Feature tests in material and composition
loops then read Rust bits instead of remapping all browser feature strings on
every call. The cache uses the features exposed by the actual device, not its
adapter, and is recreated with each device.

`wgpu-webgpu-premultiplied-canvas.patch` backports upstream trunk's WebGPU surface
capabilities, which list `PreMultiplied` beside `Opaque`, the two alpha modes its
canvas configuration maps. The ctk web UI canvas is stacked over the content
canvas and needs premultiplied alpha to show it. Drop the patch with the next
wgpu update that contains the upstream change.

`wgpu-webgpu-texture-release.patch` destroys a browser texture when the last
texture, view, bind group or unsubmitted command buffer that refers to it is
dropped, the point at which native backends free it. Upstream leaves it to the
JavaScript garbage collector, which does not see GPU memory, so replaced
textures pile up until a small tablet runs out. Textures the canvas or the
caller owns are never destroyed on drop.
`apps/layer-web-gpu/smoke/canvas-smoke.mjs` checks that no dropped texture is
left to the collector.

`wgpu-vulkan-incremental-present.patch` adds Vulkan swapchain buffer-age reporting, `VK_KHR_incremental_present` damage rectangles, retained `PRESENT_SRC_KHR` re-entry, one-shot narrowed render-pass `renderArea`, and a dedicated present queue option for GPU UI surfaces without changing Android shared presentation. `DeviceShared` owns both `submit_lock` and `present_queue_lock` and swapchain teardown holds both around `vkDeviceWaitIdle` so concurrent queue submissions, unlocked presents, and multi-surface swapchain releases stay externally synchronized.

## Android front-buffer presentation

`wgpu-core` 30.0.1 is pinned to upstream revision
`40f4a34ebaf56f9a046231f54125ad046239d3f3`, registry archive SHA-256
`14c018fce9b6270aa203c2fdd56f3cce996713534bd757e4ea58c8560b121f14`.
Its licenses and registry provenance are retained. HAL surface acquisitions
explicitly report initialized retained contents;
ordinary acquired images still require initialization. One upstream comment
trailing space is also removed.

`wgpu-lock-guard.patch` names the mutex and write guards' retained lock state
`_saved` and removes the mutex guard's unused-lint expectation. The normal,
uninstrumented build allows dead code in the ranked-lock module, so that
expectation cannot be fulfilled. Retained state still drops after the native
guards and restores lock ordering.

`wgpu-surface-discard-lost-device.patch` removes the acquired texture before
checking device validity. A lost-device return releases its metadata
without retaining swapchain semaphore references through surface teardown.
The texture inner is removed under the existing resource lock, including when
other handles still reference the texture. The lock is released before the
device check and backend discard. `AndroidRasterTest#frontBufferSurfaceLifecycle`
submits a buffered frame, destroys its device and detaches its surface in one
native worker call before checking GPU recovery and exact artwork.

`wgpu-texture-tracker-start-states.patch` keeps the first state a compute pass
needs for a texture level when the encoder already used other levels of that
texture. Upstream recorded the pass's last state as the encoder's first state
for those levels, so the submission barrier skipped the state the pass needed
first. A level that one pass writes as storage and then samples, such as an
intermediate level of a mip reduction after a copy into the base level (Liquify
originals), was written in the sampled Vulkan layout, which the validation
layer reports as `VUID-vkCmdDraw-None-09600`. Encoders that see a texture first
in a pass are unchanged. The core test
`a_level_a_pass_writes_then_samples_is_submitted_writable_after_an_earlier_copy_to_its_texture`
checks the submission barrier:

```sh
cargo test --offline --manifest-path vendor/wgpu-core/Cargo.toml --lib \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"' \
  --config 'patch.crates-io.wgpu-hal.path="vendor/wgpu-hal"' a_level_a_pass_writes_then_samples
```

`wgpu-metal-in-place-plain-passes.patch` encodes plain Metal compute and render
passes directly into the open HAL command buffer instead of closing the buffer
and inserting a separate `(wgpu internal) Pre Pass` command buffer around every
pass. Metal tracks resource hazards automatically for tracked allocations within
a command buffer, while committing each `MTLCommandBuffer` carries its own
completion and driver overhead. Plain Metal passes require a non-raw encoder
with no pending texture discards, no active debug scope, no pass
timestamp/occlusion/multiview/resolve/`StoreOp::Discard` options, only direct
binding/draw/dispatch commands, an open command buffer that has not recorded
timestamps, query resolves, debug markers, acceleration-structure builds, or
explicit transitions (copies and clears preserve that bit, and `ResolveQuerySet`
clears it on whichever command buffer is open on return), and a queue whose
strict Metal event-synchronization mode is neither active
(`hal::Queue::uses_strict_event_sync`) nor exposed via `Queue::as_hal`. If
strict event synchronization becomes active or possible after an in-place pass
opens a command buffer, that buffer closes before the next pass or non-pass
command so each subsequent native buffer captures the current relay value. After
each in-place pass, tracker transitions are merged and drained. Remove this
patch when upstream `wgpu` avoids per-pass command-buffer splits on Metal.
Regression tests live in `vendor/wgpu-core/src/command/plain_pass_tests.rs`
(add `--features metal` on macOS for the hardware Metal test):

```sh
cargo test --offline --manifest-path vendor/wgpu-core/Cargo.toml --features wgsl --lib \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"' \
  --config 'patch.crates-io.wgpu-hal.path="vendor/wgpu-hal"' command::plain_pass_tests
```

`wgpu-skip-empty-pre-pass.patch` keeps non-in-place compute and render pass
bodies closed and skips opening an empty `(wgpu internal) Pre Pass` command
buffer on every backend when a pass has no pending discard-init fixups, query
resets, indirect draw validation batches, or drained barriers. Prefix work is
checked before mutating the parent tracker so discard clears still precede
transitions to shader usages, first-use mips retain their entering state, and
consecutive write-only storage passes still emit barriers. Remove this patch
when upstream `wgpu-core` elides empty pre-pass command buffers. Checked by
`non_metal_empty_pre_pass_ordering_and_closed_fallback` in the command above.

`wgpu-disjoint-storage-writes.patch` adds an unsafe native per-dispatch opt-in,
`ComputePass::dispatch_workgroups_disjoint_storage_writes`, that temporarily
adds `STORAGE_WRITE_ONLY` to the pass-local intermediate texture tracker's
ordered-uses mask only while flushing that single dispatch's bindings.
`skip_barrier`, parent/device masks, buffers, clears, explicit transitions and
write-to-sample barriers for sources written in the same pass remain unchanged;
WebGPU ignores the opt-in and dispatches ordinarily. Metal plain compute passes
retain in-place encoding. Checked by
`disjoint_storage_writes_skips_same_write_barrier_but_keeps_source_and_ordinary_barriers`
in `vendor/wgpu-core/src/command/plain_pass_tests.rs`.

`wgpu-deferred-command-encoders.patch` checks a command encoder's native encoder
out of the device's allocator when `finish` encodes its commands, or when raw
access first opens it, instead of when the encoder is created. Encoders recorded
ahead and submitted one at a time then reuse the native encoders, and their
Vulkan command pools, that completed submissions return, however many wait
unfinished. Creation still refuses a lost device; checkout checks the device
again and reports a dropped queue as a lost device. Dropping an encoder that
neither finished nor opened raw access returns nothing; one that did returns its
native encoder once. A checked-out encoder still travels with its command
buffers through completion and reset, and empty encoders still submit. The
queue's pending-write encoder is checked out as before. Remove this patch when
upstream `wgpu-core` defers native encoder creation. Checked by
`retained_unfinished_encoders_check_out_no_native_encoder_until_they_are_finished`
in the command above, which counts checkouts for 256 and 2,048 retained
encoders on the noop device.

`wgpu-idle-command-encoders.patch` destroys a native encoder that stays in the
device's free pool while 64 others are returned to it, at most one for each
returned encoder. Upstream keeps every encoder that was ever needed at once, and
Direct3D 12 command allocators never shrink: on Intel UHD 620 each one keeps
25–33 MB, so a short burst left more than 1 GB in use. Encoders that later
submissions reuse stay in the pool. Remove this patch when upstream bounds the
pool. Checked by
`native_encoders_that_only_a_burst_needed_are_destroyed_by_later_submissions`
in the command above.

The Vulkan HAL adds `SharedDemandRefresh`, advertised only by Android surfaces
with shared-image color-attachment and copy-destination support and present
fences. It acquires one image once, retains `SHARED_PRESENT_KHR` layout, retires
a bounded pool of present semaphores using explicit fences, and limits tile
attachment loads/stores to retained render areas. Android's loader feature must
be queried through the core Vulkan 1.1 entry point; its KHR alias returns false
on both tested Mali and Adreno devices. Surface copies use the same shared
layout for instrumented HDR readback.

After the initial shared-image acquisition, the HAL skips the ordinary
acquire-semaphore reuse wait: subsequent updates do not acquire the image or
signal that semaphore again. Present-slot fences still protect every recycled
presentation semaphore. The Android host bounds outstanding updates at two,
allowing CPU encoding to overlap the preceding GPU update in queue order.
The former single-update gate serialized the pipeline; widening it without
removing the obsolete acquisition wait produced raster work followed by
acquisition timeouts and no presentation.

Lost/outdated presentation results remain latched until swapchain recreation,
so the next shared acquisition reaches the host's recovery path even though it
does not call `vkAcquireNextImageKHR` again. Rejected presents still enqueue
their fence/semaphore work; teardown waits for those fences too. Successful
updates retain the same nonblocking acquisition path. Regression tests are in
`wgpu-hal/src/vulkan/swapchain/native/tests.rs`.

Run those tests from the repository root with:

```sh
cargo test --manifest-path vendor/wgpu-hal/Cargo.toml --features vulkan --lib \
  vulkan::swapchain::native::tests \
  --config 'patch.crates-io.wgpu-types.path="vendor/wgpu-types"'
```

`wgpu-vulkan-shell-pre-rotation.patch` is retained as the historical context
for `wgpu-vulkan-past-presentation-timing.patch` and is reversed by
`wgpu-vulkan-identity-transform.patch`.

`wgpu-vulkan-past-presentation-timing.patch` lets a host tag the next present
with a `VK_GOOGLE_display_timing` id and read back the actual present times of
earlier presents, so a compositor can report when each frame reached the screen.

`wgpu-vulkan-swapchain-image-count.patch` gives a Vulkan swapchain
`desired_maximum_frame_latency` images beyond the `minImageCount - 1` that the
presentation engine keeps, where wgpu made `latency + 1` images in all
([wgpu#2869](https://github.com/gfx-rs/wgpu/issues/2869)). Android reports
`minImageCount` as SurfaceFlinger's undequeued buffers plus two: it keeps the
image on screen and one it has latched ahead. With three images, two frames in
flight waited in `vkAcquireNextImageKHR` for the display to release one.
Surfaces that keep one image are unchanged. The swapchain tests above cover it.

`wgpu-vulkan-buffered-discard.patch` retains an unsubmitted buffered Vulkan
swapchain acquisition on `discard_texture` (index, semaphore slot and
suboptimal status, with no semaphore `Arc`s held across teardown) and reissues
it on the next `acquire` without another driver acquire, slot advance or
presentation credit. Discarding after submission latches `Outdated` while
preserving any stronger error; unsubmitted shared-present acquires stay on
their once-acquired path. The swapchain tests above cover both state
transitions and a real headless buffered acquire/drop loop.

`wgpu-vulkan-identity-transform.patch` removes the mutating Vulkan pre-rotation
query/setter, keeps swapchain `pre_transform` at `IDENTITY`, and exposes a
read-only `supports_identity_transform` capability check on `NativeSurface` so
Android can require identity pre-transform without mutating surface state.

Android uses shared presentation for retained SDR and HDR ink when the driver
supports it; other drivers use FIFO ink with a frame latency of one. Camera
navigation uses FIFO until a new paint contact. Other platform hosts retain
their existing presentation modes. [Android presentation](../docs/platforms/README.md#android-presentation)
describes the host side.

## ICC Lab table encoding

`moxcms` 0.9.1 is the BSD-3-Clause OR Apache-2.0 crate from revision
`1e5305c77a0523acbd96721385ebe6dadfab6bc9`, registry archive SHA-256
`396077b717181ce3f9a6b66739b269b82d756be5ec0f76be0bc40a7c51775830`.
Its library sources, original manifests, licenses and registry provenance are
retained. The unrelated `moxcms` 0.7.11 image dependency stays on crates.io.

`moxcms-lab-table-encoding.patch` selects PCS Lab normalization from the actual
intent table and direction. `mft2` uses legacy 16-bit Lab encoding in both v2 and
v4 profiles; `mft1` and modern multi-stage tables do not. Sampled transforms and
Katana stages share this rule. Missing colorimetric or saturation tables fall
back to the perceptual table in the same selector used to execute the transform.
Synthetic tests cover both directions, profile versions, mixed table types and
intent fallback. Independent LittleCMS fixtures retain their original bounds.
No external ICC profile is copied into the repository. Remove this vendor when
a qualified upstream release includes the correction.

```sh
cargo test --locked --manifest-path vendor/moxcms/Cargo.toml --no-default-features --features extended_range,options,any_to_any --lib conversions::lut_transforms::tests
```

## Windows UI Automation `ItemStatus`

`accesskit_windows` 0.35.2 is the published MIT OR Apache-2.0 crate from
<https://github.com/AccessKit/accesskit>, revision
`f3026222559c7f5f46d8f25cb7404de68eb149f0`, registry archive SHA-256
`498668b90da9995302a0055aaecad4756932333da2ddef6baee1c00844c430fc`. Its sources,
manifest and registry provenance are retained; Cargo's generated cache marker,
package lockfile and unnormalized manifest copy are omitted.

`accesskit-windows-item-status.patch` maps `accesskit::Node::state_description`
to UI Automation's `UIA_ItemStatusPropertyId` (including property-change
events through the existing `properties!` macro) without affecting
`InvokePattern` eligibility. Remove this vendor once upstream `accesskit_windows`
exposes `UIA_ItemStatusPropertyId`.
