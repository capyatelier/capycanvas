# Memory architecture plan

[Developer guide](README.md) · [Rendering and composition](../internals/rendering.md) · [Region and scale composition](../rendering/display-composition.md) · [Performance targets](../PERFORMANCE_TARGETS.md)

**Status: proposed.** Milestone 1 fixes the unbounded GPU growth behind issue #24
and the slowest tab switches, and should land first. Later milestones change
where authored pixels live.

## Goal

A drawing of any size and layer count opens, paints, pans and zooms at its tier's
frame rate on a device whose memory it fits on disk. RAM and VRAM hold what the
current view and the current edit need. The document and its history live on
local disk, and every other copy is a cache that can be dropped.

These rules define the end state:

- **Resident memory follows the screen.** GPU memory and the RAM the renderer
  needs are a bounded number of window-sized images plus the area being edited,
  not a function of layer count, photo size or history depth.
- **No frame waits.** Input, presentation and composition never wait on disk,
  decoding, upload or a budget decision. Missing detail shows the finest level
  that is resident, down to a root overview that always is.
- **Edits start promptly.** A presentable frame is not an editable layer. The
  tiles a stroke, transform or filter needs are prepared ahead of every
  speculative job, and the first dab after a layer, tool or view change has its
  own latency gate.
- **One copy of record.** Each authored tile has exactly one durable copy, in the
  session store or in the saved package. Every other copy can be dropped at any
  time without loss.
- **One budget per process.** A budget manager owns every cache's share of RAM
  and VRAM for every window and document in the process, from the operating
  system's and driver's live figures and the painter's memory limit. Caches don't
  size themselves from constants or from their own share of headroom.
- **Use RAM eagerly, never greedily.** Within the budget, keep every copy that
  will save work later; never keep a copy that saves nothing. The budget is a
  ceiling, not a target.
- **Small display errors are acceptable.** Display data uses half floats; only
  data that half floats would get badly wrong, and the tiles being edited, use
  RGBA32F.
- **Tab switches are immediate.** A recently used drawing appears on the next
  frame and takes a stroke at once; a switch never waits for disk writes,
  captures or a renderer rebuild.
- **One implementation.** Discrete and unified memory differ in parameters
  chosen at startup, not in separate code paths.

## What fails today

| Area | Today | Effect |
| --- | --- | --- |
| Scene scratch | `Scene::reserve_format` appends 1 MiB RGBA32F pages with no limit. Display-graph evaluation reserves before fallible steps (`objects` in `crates/layer-render-wgpu/src/scene/scale.rs`, `combine` in `crates/layer-render-wgpu/src/scene/scale/graph.rs`), and deferred recovery truncates jobs without releasing them. | Pages leak while object work defers: several GB on Linux and Windows, growing with no input. |
| Presentation while deferred | `presentation_views` returns nothing when object work defers and no display backup exists. | The view keeps an old frame. |
| Budgets | Each cache takes a fixed size (decoded tiles 512 MiB, display 608 MiB, object results 64 MiB × 2) or a quarter of the headroom reported when it was admitted; history takes a quarter of the RAM limit, from 512 MiB to 2 GiB. | Caches don't see each other; together they can exceed the device, or starve one another. Nothing reacts to memory pressure. |
| Imported photos | A `SourceImage` keeps every LZ4 tile in RAM. LZ4 doesn't compress RGB photo tiles. A fixed 512 MiB per-document asset limit refuses further imports. | Two RAM copies of each photo (tiles plus decoded cache), and a refused 15th 12 MP photo on a 64 GB machine. |
| Opening a file | `ResourceReader` materialises every tile into RAM and transcodes deflate tiles to LZ4. | RAM grows with document size on open. |
| Spill | `raster_storage::Bytes` supports `Disk` and `External` backings, but only parked tabs use them. `Disk` reads seek synchronously on the decode worker, with no read cache. | The open document can't use the disk. |
| Recovery | `SessionStore` writes every tile as its own file (`resources/<id>.bin`), each created, written, synced, renamed and its directory synced (`crates/layer-core/src/package/session_store.rs`). Live tiles never point at those files. | A first checkpoint of about 2,000 tiles takes 6.6–8.6 s, about 3.5–4.7 ms a tile (Linux, RTX PRO 6000 workstation, 2026-11-01). RAM keeps the only copy the editor uses. |
| GPU precision | Paint pages, scratch and display levels are RGBA32F. | 16 bytes per pixel where the document stores 3–8. |
| Complete hierarchy | An optional full-document RGBA32F pyramid including level 0, kept even when image objects make it unusable. | A blank 61 MP document holds 1.22 GB of GPU memory on an RTX PRO 6000 (Linux, 2026-10-31). |
| Scheduling | One first-in, first-out decode pool (up to three workers, eighteen jobs) for every window; no viewport priority, no motion prediction, partial cancellation. | Work for views the painter left competes with the current one. |
| Parked tabs | Inactive documents spill to disk once together they pass a fixed 64 MiB, whatever RAM is free. | Switching back to a tab reads from disk even on a machine with RAM to spare. |
| Tab switches | Every host drops the outgoing renderer and builds a fresh one for the incoming drawing. Hosts wait for captures, recovery writes or spills first (see [Tab switches](#tab-switches)). | Each switch recompiles or re-prepares and recomposes the incoming drawing. |
| Windows | wgpu's D3D12 backend creates a 64 KiB sampler-index buffer for every bind group with samplers (`vendor/wgpu-hal/src/dx12/device.rs`). | Adds about 6 % to every scratch page and counts as committed RAM. |

What we keep: immutable, content-identified tiles shared by history, captures
and parked tabs; the display hierarchy (window, adjacent level, overview); the
expression graph with cached branches; per-frame tap and page limits; idle-only
exact refinement; the `Disk`/`External` backings; OPFS storage on the web.

## Terms

| Term | Meaning |
| --- | --- |
| Tile | A 256 × 256 block of one plane of one source at one level. |
| Level | A power-of-two reduction; level ℓ has 1/2^ℓ of the pixels per axis. |
| Window | The page-aligned region of a level the current view needs, plus a margin. |
| Stream | A sequence of tiles that composition reads for new screen area: one layer, or one cached composite. |
| Pool | A physical memory the budget manager allocates from: VRAM and RAM on discrete GPUs, one shared pool on unified devices. |
| Pivot | The edit target with cached composites of what lies below and above it. |

## Data classes

| Class | Examples | Copy of record | May be dropped |
| --- | --- | --- | --- |
| Authored | Photo tiles, committed paint, coverage, wetness, history versions | Session store or saved package | Every in-memory copy |
| Derived | Image mips, reduced source levels, composite pages, Navigator image | None; rebuilt from authored data | Always; some are cached on disk |
| Working | Edited tiles in RGBA32F, brush material state, stroke coverage | The stroke until it commits | No, while the stroke or transform is open |
| Transient | Decode buffers, upload ring, readback, scratch pages | None | After the work that holds them completes |

## Residency classes

Every derived and authored copy in RAM or VRAM belongs to one class. Eviction
takes from the lowest class first and, within it, by the lowest
`recent use × refetch cost ÷ bytes`. Optional retention yields to any class.
Otherwise optional work (the Navigator, prefetch and refinement) never evicts
what a higher class used this frame or the last, and refinement never evicts
what visible or authored work last used. Work that does not fit is refused and
waits, instead of retrying every frame, until enough room is released or
belongs to entries it may now evict. A refused
required admission releases the decoded tiles, object results and mips that no
class used this frame or the last, down to the optional line, so finished
inputs never hold the room reserved for required work.

| Class | What | Where | Leaves when |
| --- | --- | --- | --- |
| Pinned | Tiles the current frame reads; working tiles; tiles leased by encoded commands; the root overview; dirty authored data: captures not yet published and tiles not yet durable | VRAM or RAM | Their commands complete, the stroke commits, or the data is durable |
| Edit-ready | The dependencies of pending contacts and operations; then a bounded neighbourhood of the edit target around the pointer, sized by what the current tool reads (brush radius, smudge and wet-paint support, filter halo) | VRAM, compressed copies in RAM | The target, tool or pointer moves on |
| Visible | Window pages at the presented level and the adjacent level; admitted pivot images | VRAM, with compressed copies in RAM | The view moves away |
| Ahead | Pages in the direction of motion; the next level during a pinch; tiles a queued operation will read | RAM, then VRAM as they near the view | The prediction changes |
| Warm | Durable authored tiles: recent history, parked tabs and other windows' drawings, everything off screen | The OS page cache, over the store and package files; Capy's heap keeps only a small hot set | The OS reclaims the page cache; the hot set leaves when its tiles stop being reused |
| Warm derived | Recently visible pages, per-layer reduced windows and overviews | VRAM, and compressed in Capy's heap | The budget needs the room |
| Cold | Everything else | Disk | Never; the store is the copy of record |

Only the root overview is guaranteed resident: one whole-document image of at
most about 1 MP, which guarantees a presentable frame. Per-layer overviews and
pivot images are admitted from the same allowance as the graph's branches, so
the resident bound is a fixed number of admitted images plus the edit-ready set,
not one image per layer.

**Edit readiness.** Edit-ready is bounded and ordered:

1. The dependencies of a pending contact or operation come first: the
   neighbourhood restoration already derives for brushes, materials, Liquify
   and retouching (`crates/layer-render-wgpu/src/raster/staging.rs`). Nothing
   optional joins that set, so no prewarm can delay a real contact.
2. Then a bounded neighbourhood around the pointer, sized by the tool's reach and
   capped in pages and bytes, prewarms when a layer, tool or view changes.
3. A wider prewarm of the target under the view is optional idle work, below any
   missing visible detail. At Fit that would be the whole document, so it is never
   required.

Readiness can be partial: a stroke starts as soon as its own neighbourhood is
prepared. Input stays ordered: as today, the engine holds a contact until its
restoration is prepared (`crates/layer-engine/src/canvas.rs`), so a cold edit
is late, never wrong. The gates measure that first-dab latency after a Navigator jump, a
layer change and a lazy open.

## Memory pools and budgets

### Sources

| Host | Budget queries | Pressure signals | Hard limit |
| --- | --- | --- | --- |
| Windows | `GlobalMemoryStatusEx` available physical memory and commit; DXGI `QueryVideoMemoryInfo` local and non-local budgets | `CreateMemoryResourceNotification` (low memory); `RegisterVideoMemoryBudgetChangeNotificationEvent` | Commit limit; job objects |
| Linux | `MemAvailable`; the process's cgroup v2 `memory.max`, `memory.high`, `memory.current` without the file cache in `memory.stat`; `VK_EXT_memory_budget` | PSI triggers on the cgroup's `memory.pressure` | cgroup limit; OOM killer |
| Android | `ActivityManager.MemoryInfo` (`availMem`, `threshold`); Vulkan budget where present | `onTrimMemory`, which since API 34 reports only `UI_HIDDEN` and background levels | Low-memory killer |
| iPadOS | `os_proc_available_memory`; Metal `recommendedMaxWorkingSetSize`, `currentAllocatedSize` | `UIApplication` memory warnings; dispatch memory-pressure source | Jetsam limit |
| macOS | `host_statistics64`; Metal working set | Dispatch memory-pressure source | Swap and compressor |
| Web | `navigator.deviceMemory` (coarse, at most 8 GiB); none for the GPU | GPU `out-of-memory` error scopes; device lost | wasm32's 4 GiB; the tab |

The queries are sampled about once a second off the frame path
(`crates/layer-render-wgpu/src/memory_sample.rs`). Android reads
`ActivityManager.MemoryInfo` there through `apps/layer-android-gpu/src/system_memory.rs`
and treats its `lowMemory` as pressure (`crates/layer-core/src/memory_budget/system.rs`);
`onTrimMemory` and `onLowMemory` arrive as pressure through
`crates/ctk-android/src/lifecycle.rs`.
Linux reads cgroup `memory.high` as pressure and the web halves its budget after
a GPU out-of-memory error. On Windows, DXGI's budget change event makes the
sampler read the new budget at once (`BudgetWatch` in
`crates/layer-render-wgpu/src/display_memory.rs`). The other signals above are
not subscribed yet.

### Computing the budget

The budget manager keeps one ledger of every allocation it has granted, by pool
and class, so it never needs a cache to guess its share from headroom.

**RAM (discrete) or the whole pool (unified):**

```text
target_ram(t) = max( floor,
                     min( memory limit, process headroom,
                          ours(t) + max(last 3 available samples) − reserve − band ) )

memory limit = the internal override, or share × physical by default
process headroom = ours(t) + max(0, process limit − process usage)
band = reserve / 4
```

- `available(t)` is the OS figure above; `ours(t)` is what the ledger holds, so the
  budget measures headroom as if our caches were free.
- Without available samples, use the memory/process ceiling. Without process
  usage, use the process limit; without that limit, omit its cap.
- `reserve` keeps room for the system and other apps: max(10 % of physical,
  1 GiB) on desktops, max(15 %, 0.75 GiB) on tablets. Android uses its own
  low-memory line, `MemoryInfo.threshold`, instead: its low-memory killer frees
  cached apps for the foreground app, so availability recovers as Capy grows.
- `share` is the default limit: 0.6 of physical memory on desktops, 0.45 on
  tablets. The internal override replaces it, higher or lower; the reserve still
  applies, so a high override never makes the system kill Capy.
- `floor` is the smallest working budget, about 384 MiB: pinned and visible
  classes for one window.
- On unified devices GPU allocations count against this pool, and Metal's
  recommended working set caps the GPU part.

**VRAM (discrete):**

```text
B_vram(t) = 0.8 × driver budget(t) − fixed allocations
```

- The driver budget is DXGI's local budget or the device-local heap budget from
  `VK_EXT_memory_budget`. It already accounts for other processes. Without one
  (RADV disables the extension), use 0.5 × the local heap and rely on allocation
  failure handling.
- The 20 % margin matters on Windows, where going over the budget does not fail:
  WDDM moves allocations into shared system memory and GPU reads then cross PCIe.

**Web:** start from `0.25 × deviceMemory`, capped by wasm headroom, and a GPU
budget of 1 GiB on desktop user agents and 512 MiB otherwise. Halve the GPU
budget after an `out-of-memory` error scope; rebuild at half after a device loss.

**Change over time:** a pressure signal or three samples below the reserve cuts
the grant by 25 % on the first trip, or to the target if lower. Held pressure
allows further target reductions but no growth. Outside pressure, follow target
drops below 90 % immediately; grow by at most 10 % every five seconds when the
minimum of the recent three samples clears reserve plus band. Process and user
ceilings apply immediately, subject to the working floor. Re-read driver budgets on
Windows' change event, otherwise about once a second off the frame path.

### Controls

Pool budgets, cache shares, spill, prefetch distance and undo depth are
automatic, and Capy returns everything it can rebuild to the OS. Painters get
one setting in shared Preferences (`crates/layer-ui/src/settings.rs`), with its
text in every Fluent catalog:

- **Scratch disk** (desktop only): where the session store lives. The default is
  the existing session folder. Painters with a small system drive and a large
  second drive need to choose; Capy can't know which drive they want filled.

There is no memory limit in Preferences. An internal override caps Capy's own
memory (its heap, and on unified devices its GPU allocations) for testing and
support; the OS page cache is outside it. Whether painters ever need a limit is
decided later from the memory diagnostics below.

### Memory diagnostics

The Stats panel (`crates/layer-ui/src/stats.rs`) shows a Memory section shared by
every host: one Memory meter when the GPU shares the computer's memory, or a RAM
meter and a GPU meter when the GPU has its own. Each fills to the OS or driver
reading against the computer's RAM or the card's memory, split into memory in use
(pinned, up to what Capy holds), cache and the rest of the app, with a known
allowance as a notch. A warning chip appears when the memory Capy holds passes
the allowance or the system is low on memory. The parts, the graphics share, the
process peak and refused imports are in the tooltips. They are copied snapshots
of what the budget manager already keeps, never read on the frame path.

Low memory normally shows only as slower sharpening. Messages appear only when
new work can't be admitted (see below) or when the store can't grow: then Capy
keeps tiles in RAM and asks the painter to free space or choose another scratch
disk.

### When required memory runs out

Pinned data, including dirty authored tiles, can't be evicted. The ledger keeps
it as a bounded debt: pending captures, unpublished outputs and write-behind
each have a ceiling inside the budget, charged until they complete.

- **Debt always drains.** Under pressure only speculative work is deferred.
  Accepted captures, durability writes and renderer retirement keep bounded
  forward progress, within the resumed-input delay bound, so the debt shrinks
  and the next operation can be admitted.
- **New operations are refused, not failed.** When a new stroke, import or
  filter would exceed what is left after evicting every evictable byte, Capy
  keeps the drawing and its navigation working and refuses the operation with a
  message saying memory is full, instead of failing an allocation.
- **A stroke in progress always finishes.** Pen-down reserves the stroke's
  commit and cancel capacity and a continuation allowance for the pages it may
  reach next. When a growing stroke uses that allowance up, new dabs wait in
  order for captures to drain, as backpressure: presentation continues and no
  sample is dropped. If the shortage lasts (RAM exhausted and the disk full),
  the stroke commits what has been painted, nothing is lost, and the next stroke
  is refused.
- **Limit changes are gradual.** Lowering the memory limit or a pressure signal
  shrinks caches through bounded work after presentation, never inside a frame
  or a stroke.
- **Web without storage.** When OPFS is unavailable or over quota, the open
  drawing runs RAM-only under the same rules.

### Eager, not greedy

The budget is a ceiling, not a target, and RAM holds three kinds of data:

| Tier | Holds | Managed by |
| --- | --- | --- |
| Capy's heap | Dirty authored tiles until durable, buffers in flight, a small hot set of tiles reused within seconds, derived data with no file behind it | The budget manager |
| OS page cache | Durable authored tiles: the session store's packs, saved packages, derived mip files | The OS, which keeps them while RAM is free and drops them first under pressure |
| GPU | The view, the edit target, pivot images and composites | The budget manager's VRAM pool (part of RAM on unified devices) |

- **Keep in the heap only what must be there.** Once a tile is durable in the
  store, Capy drops its heap copy unless the tile is in the hot set; the page
  cache already holds the same bytes, so a second copy would waste RAM. Clean
  file pages are the cheapest memory to reclaim: the OS drops them, while
  anonymous heap has to be swapped or compressed, and LZ4 tiles barely compress.
  The page cache still uses physical RAM, and a cgroup v2 limit still charges it
  to Capy (`memory.current`), but the kernel drops it before that limit stops
  anyone, so admission counts it as free, as `MemAvailable` does. What changes
  is that the process's private memory (Task Manager's private working set,
  iPadOS's footprint, Android's PSS) no longer carries a second copy.
- **Let the page cache be eager, and plan for misses.** On a machine with free
  RAM the OS keeps the pack pages it has read or written, so a drawing often
  stays in memory and panning rarely reads the disk. That residency is
  best-effort: under pressure the OS or Android's low-memory killer reclaims it.
  A miss costs a read on a worker while the frame shows a coarser level; the
  first dab after a miss waits for its neighbourhood, which the latency gates
  measure.
- **Read through the cache, never around it.** Reads are positional (`pread`,
  `ReadFile`) on workers and decode straight from the read buffer. Advisory
  hints (`posix_fadvise` `WILLNEED`, `F_RDADVISE`) are free to be ignored; real
  prefetch reads are accepted jobs with leased buffers, bounded outstanding
  bytes, and ownership until completion, including after a cancel (Windows
  overlapped reads keep their buffer until they complete), and a demand read
  takes over a prefetch already in flight instead of reading again. No direct,
  cache-bypassing I/O and no memory mapping (see the session store). Estimated,
  not measured: a cached 256 KiB tile costs a system call, a copy and an
  integrity check, perhaps 20–80 µs on a worker, before decoding and upload; a
  fast three-stream pan reads up to about 900 tiles a second. Read, check,
  decode, convert and upload are budgeted separately, and the hot set's size
  follows measured reuse and first-dab latency.
- **Don't keep:** a decoded CPU copy of a tile that is already on the GPU, or
  any decoded copy once its upload completes; prefetch beyond the view's
  predicted motion; whole-document decoding or mip chains for layers no view
  needs; copies of tiles nothing references.
- **Web:** the browser exposes no page cache, so the web host keeps a small
  compressed heap cache over OPFS and lets the browser manage the rest.

The fixed 64 MiB parked-tab budget goes away: parked tabs' tiles are durable and
live in the page cache, and their scenes are Warm in VRAM.

### Windows and processes

One budget manager serves the whole process: every window, document, tab and
renderer draws from the same ledger and the same pools. The focused window comes
first; other visible windows keep their presented images and drop to Warm for
everything else; parked tabs follow.

| Host | Windows today | Change |
| --- | --- | --- |
| Linux | One `org.freedesktop.Application` owner (`single_instance.rs` in `ctk-wayland`); a second launch hands its files to the running instance | None |
| Windows | New Window opens in the same process; a second launch hands its files to the running instance (`claim_or_forward` in `apps/layer-windows-gpu/src/lib.rs`) | None |
| Android, iPadOS, macOS | One process for all windows and scenes | None |
| Web | Each tab is its own page, wasm instance and GPU device | None: each tab keeps its own budget, and the browser manages memory across tabs |

### Admission

- Importing or pasting checks free disk space for the tiles and RAM for the
  decoder's transient peak; it never compares against a per-document constant.
  The 512 MiB asset limit becomes a disk check.
- Decoders stream rows into tiles where the codec allows (JPEG, PNG, TIFF, WebP),
  so their peak is a band, not the whole image. Progressive JPEGs and the layouts
  the row decoder does not read still decode the whole image first.

### Hidden windows give memory back

When a window is minimized or hidden, or the app goes to the background (Linux
suspension, Windows minimizing, Android `onStop`, iPadOS backgrounding, the web's
`visibilitychange`), its Warm data drops to the bottom of the eviction order and
its pending write-behind continues within its usual bounds; on Android and
iPadOS, where a backgrounded app is killed first, its Warm data and parked scenes
are released once no capture or command still holds them. Its presented image
and root overview stay, so showing it again is immediate and the rest refines as
after a tab switch. On Apple the background write time is limited, so nothing
waits for write-behind to drain.

### Shader cache across launches

Every launch, new device and first use of a brush compiles its shader recipes
today. On Vulkan (Linux, Android and Windows' fallback) a persistent wgpu
`PipelineCache` speeds those compiles up; a hit still builds the pipeline, and
desktop drivers already keep caches of their own, so the gain is measured, not
assumed. The cache is a bounded private file written atomically with an
integrity check, loaded and saved off the UI and input paths, and dropped
silently when it is missing, stale, truncated or corrupt; it never fails
startup. D3D12 and Metal rely on their driver caches.

## Session tile store

The session store is the open document's copy of record until it is saved, and
the recovery copy. It replaces recovery's one-file-per-tile layout with packs.

- **Layout:** append-only pack files with stable identities, about 64 MiB to
  start (a parameter, tuned against read locality, dead space and compaction
  peaks), sealed when full. Each import or checkpoint batch is written in
  spatial order per layer, so neighbours usually sit together; later edits land
  elsewhere, so readers coalesce adjacent indexed ranges up to a byte cap
  rather than assume locality. Locations reuse the package's pack records (`{"pack", "offset"}`,
  `docs/reference/capy-package.md`), indexed in memory by tile identity: about 40
  bytes per tile, 0.2 MB for the 28-photo document.
- **Writing:** one writer per store, as the existing owner lock enforces across
  windows and processes, appends new tiles sequentially at low I/O priority. A
  checkpoint commits in a batch: append its tiles, sync every pack it touched,
  durably publish the names of any new packs (on Unix by syncing their
  directory), then atomically publish the generation metadata and head. That is
  a number of syncs proportional to the packs touched plus the publication
  steps, instead of several per tile. The sync is `fdatasync` on Linux and
  Android, `FlushFileBuffers` on Windows, and `F_FULLFSYNC` on Apple, where
  plain `fsync` doesn't flush the drive's cache. Once a tile is durable its
  `Bytes` records the location and its heap copy is dropped unless hot.
- **Writes never starve reads.** I/O priority hints are aids, not guarantees, so
  queued write bytes, concurrent sync cohorts and compaction bandwidth are
  bounded process-wide, checkpoints coalesce, and required reads have their own
  workers that never wait behind a sync. Compression and integrity work for
  writes runs under the same work limits as other background work.
- **Reading:** an IO queue with the residency classes as priorities, cancellation
  by view generation, positional reads through the page cache and the small hot
  set in the heap. Reads never run on the input, render or presentation thread.
  `Bytes::ready` reports a pending `Disk` read as not ready, like `External`.
- **No memory mapping.** A fault on a mapped page blocks its thread on the disk,
  can't be cancelled and is invisible in code review, so a stray access on the
  render thread drops a frame; worker reads have explicit completion and
  errors. An I/O error or a removable drive becomes a SIGBUS instead of an error
  value. Handles of any kind still need explicit sharing modes on Windows (read,
  write and delete sharing) plus leases, for appends, compaction and atomic
  saves.
- **Opening a saved file:** when the package has a valid embedded preview (a
  PNG of up to 512 px, validated by `crates/layer-core/src/package/preview.rs`),
  show it as a temporary picture of the drawing, decoded on a worker and placed
  with the output framing and SDR treatment the package contract gives it,
  until the drawing's own overview replaces it. A missing or unusable preview
  falls back to the normal opening frame; a preview never seeds editable pixels
  or counts as readiness, and a late decode never replaces a newer overview. Keep
  deflate tiles in the package and read them on
  demand, through an immutable lease on the package file that the document,
  its history and every job hold. `.capy` already stores tiles in uncompressed
  pack members located by its resource table, so this needs no format change. Transcode a
  tile into the store's LZ4 when it is first read or at idle. Saving copies
  unchanged tiles straight from the leased original; an atomic save over the
  same path keeps the old file alive for its leases. Before a recovery generation
  refers to a tile, that tile is in the store, so recovery never depends on the
  original file. Package and store reads are both asynchronous; the transport's
  synchronous `poll` stays on workers.
- **Codec:** LZ4 for paint, which compresses well; a fast predictive codec for photo
  tiles, which LZ4 leaves at raw size. Both must decode at over 1 GB/s per tablet
  core, so decoding stays cheaper than an SSD read.
- **Durability order:** a tile stays Pinned until its pack data is synced. A
  recovery generation's metadata and head are published only after every tile it
  names is durable, and the previous good generation stays until the new one is
  complete. A commit still only in RAM is covered by the next generation; that
  window is the recovery interval, as today. Durable metadata records each
  pack's committed extent; a range is read only after its length and checksum
  check out, and bytes past a committed extent are reused only when no head,
  previous generation or live lease can reach them. The recovery validator
  learns to accept holes, as package readers already do.
- **Reclaiming space:** a record is dead only when no document, history step,
  capture, save, export, reader or current or previous durable generation refers
  to it. [Compaction](#compaction) reclaims packs that are mostly dead.
- **Compatibility:** recovery copies are saved data
  ([saved data compatibility](testing.md#saved-data-compatibility)). New builds keep
  reading the one-file-per-tile layout. Leaving packs untouched isn't enough on
  a downgrade: an older build could fall back to a previous generation, commit,
  and clean up the newer generation's metadata. So the packed layout's heads and
  metadata live in their own namespace, which released builds neither read nor
  clean, and the per-tile store a drawing migrates from is retired the way stores
  already retire. Tests run the whole cycle against each released layout:
  upgrade, downgrade, open, edit, checkpoint, clean up, upgrade, and the newest
  artwork and history must survive or be explicitly preserved.
- **Durability scope:** the guarantees assume a local filesystem. A scratch disk
  on a removable or network drive works, but recovery from it is best-effort if
  the drive goes away.
- **Where it lives:** the existing persistent session roots (Android's
  `noBackupFilesDir`, Apple's Application Support), never a disposable cache
  directory. New and compacted packs use the default first-unlock data
  protection on Apple; when storage is unavailable, the good generation stays
  and writing resumes later.
- **Storage speed:** Capy assumes an SSD or tablet flash. On a slower drive the
  page cache still often keeps the drawing in RAM while memory is free.
- **Web:** the existing OPFS store, extended from parked tabs to the open
  document, with tile-sized reads instead of whole-chunk loads.

### Compaction

Edits, undo pruning and closed drawings leave dead records in sealed packs.
Compaction copies a pack's live records into the open append pack and deletes
the old pack once nothing reads it.

- **What qualifies:** a sealed pack whose live bytes have fallen below half,
  with at least 16 MiB dead. Packs are taken in order of most dead bytes per live
  byte copied, so the cheapest space comes back first. The open pack is never
  compacted.
- **When it runs:** only when the store's dead bytes pass a quarter of the store
  or 256 MiB, or the scratch disk's free space falls below its reserve; and then
  only while the drawing is idle: no stroke, transform, filter preview or camera
  motion for two seconds, and no tab switch or checkpoint in flight. It never
  runs while an iPadOS app is in the background. Saving or closing a drawing
  needs no compaction: the saved package holds only live tiles, and a closed
  drawing's store is retired whole.
- **How it yields:** it copies in chunks of at most 4 MiB at low I/O priority,
  under the work arbiter's background budget, and stops between chunks the
  moment input arrives; a stopped compaction leaves an unpublished partial pack
  that the next run reuses or deletes. Bandwidth is capped, so required reads
  never queue behind it.
- **How it stays safe:** it reserves the destination space before starting,
  makes the copies durable, publishes the remapped index atomically, then deletes
  old packs whole once their readers' leases end; packs are never truncated. On
  failure the source packs and the good head stay. At startup any pack no head
  or lease reaches is deleted.
- **How it keeps the cache clean:** compaction reads and writes mostly cold
  records, which would otherwise push hot pages out of the page cache. Its old
  pack ranges are dropped from the cache after copying (`posix_fadvise`
  `DONTNEED` on Linux and Android, `F_NOCACHE` on Apple, sequential-scan handles
  on Windows), and records known to be cold are dropped from the cache after
  they are written; hot records keep their cached pages.

### Keeping hot tiles in RAM

Capy can't pin the page cache, so the tiles it will need next are kept in places
it controls, and the page cache serves everything else:

1. **GPU first.** Visible, Edit-ready and Ahead pages stay on the GPU; the store
   is only read when a page was never loaded or was evicted.
2. **The hot set guarantees the next second.** Capy's heap keeps the compressed
   bytes of every tile that a Pinned, Edit-ready or Ahead page depends on and
   that isn't on the GPU, plus tiles reused within the last few seconds: the
   edit target under the view, the prefetch ring, recent undo states. It is
   sized from measured reuse within the budget, and is the last data trimmed
   under pressure before Pinned.
3. **The page cache keeps what is warm, and isn't polluted.** Normal reads keep
   their pages recently used. Read-ahead hints (`WILLNEED`, `F_RDADVISE`) go out
   for the ring before it is needed. Reads that won't be repeated (export,
   save, compaction, thumbnail generation) drop their pages after use, so a
   one-off pass over the drawing never evicts the working set.
4. **Locality helps read-ahead.** Batches are written in spatial order, and
   readers coalesce adjacent ranges, so one read brings in a tile's neighbours.

### Reads never stall the frame or the pen

- **No thread on the critical path touches storage.** The input, UI, render and
  presentation threads never read a file, wait on a worker, take a lock held
  across I/O, or touch mapped memory. Every tile request from them is a
  non-blocking residency query: resident pages are used, missing ones are
  requested and replaced by a fallback. Completed reads reach the render owner
  through a queue it polls once per frame.
- **The view falls back to an approximation.** A missing page uses, in order,
  the next coarser level that is resident, resampled; then the layer's or
  composite's overview; then the root overview, which is always resident. A
  frame is never black and never waits; completed reads replace fallbacks a few
  pages a frame, within the arbiter's upload budget, so a burst of arrivals
  can't spike frame time.
- **Strokes start on time where they can.** Edit-ready prewarms the pointer's
  neighbourhood before the pen lands, so a dab usually finds its tiles ready. If
  one doesn't, its input is kept in order and nothing is dropped; the cursor,
  view and the rest of the UI keep moving. Dry brushes that don't read the
  destination draw their existing preview tail over the fallback at once, and
  the exact ink replaces it when the tiles arrive. Brushes that read the
  destination (smudge, mixing stamps, blur) wait for their own neighbourhood: by
  estimate, a page-cache hit costs tens of microseconds and a 512 px brush's
  nine tiles from an SSD a few milliseconds, about a frame of ink delay.
- **Slow storage degrades, never blocks.** On a slow or removable drive the view
  stays coarse longer and ink waits longer; frames, the cursor and navigation
  keep their rate. A read that fails reports an error for that tile and keeps
  the good copy elsewhere if one exists.
- **Tests make misses happen.** Windowless tests use a store reader that delays
  or fails reads (a generic reader seam, not a production switch) and assert
  that frames keep presenting with fallback pixels and that the stroke's final
  pixels are exact. Device rows evict the store from the page cache before each
  run (`posix_fadvise` `DONTNEED` on the store files needs no root) and record
  frame cadence, fallback duration and first-dab latency cold and warm.

## Derived cache

- **Image mips** are built per window from the tiles the view needs, at the
  document's depth, instead of from every level-0 tile. A complete chain is built
  at idle, nearest the view first, and written to an on-disk derived cache keyed
  by image identity, level and working colour space. A new session reads them
  instead of rebuilding.
- **Composite pages** replace the complete hierarchy. The display hierarchy keeps
  its window, adjacent level and overview; pages outside the window go into a
  sparse page cache (VRAM, then compressed in RAM), so panning back reads one
  stream. The all-or-nothing full-document RGBA32F pyramid is removed.
- The derived cache never enters `.capy` and is capped locally (2 GiB by default,
  oldest first).

## GPU formats

Small display errors are acceptable; display data uses half floats. The
exception is data half floats would get badly wrong, not slightly: effects run
in extended range even in 8- and 16-bit documents (`FX_EXTENDED` in
`crates/layer-render-wgpu/src/effects.rs`), Exposure spans ±126 EV, and float
paint can exceed half-float range. Raising Exposure by 20 stops and lowering it
again returns white through RGBA32F, but 0.06 through a half-float step between.
Marking only an effect and its consumers isn't enough: Exposure +24 EV above a
composite of near-black Multiply layers needs its input's tiny values, which a
half-float input would already have flushed to zero. So precision is propagated
both ways. An extended-range effect, a float source, everything downstream of
them, and the whole input ancestry of an extended-range effect keep RGBA32F.
Changing such an effect's gain invalidates its half-float caches.

| Data | Format |
| --- | --- |
| U8 source slots and level-0 view tiles | `Rgba8Unorm`, with an `Rgba8UnormSrgb` display view for sRGB transfer; source interpretation determines conversion |
| U16 source slots and level-0 view tiles | Lossless RGBA codes packed into `Rg32Uint` on every backend |
| Source slots acquired by an exact consumer | Promoted in place to premultiplied `Rgba32Float` until ordinary eviction; display identity stays unchanged |
| Reduced levels, mips, composites, pivot and operator images, scratch | `Rgba16Float`, premultiplied, in the blend space |
| Extended effects, float sources, their downstream nodes and the input ancestry of extended effects | `Rgba32Float` |
| Working tiles of the edit target; brush material; exact evaluation | `Rgba32Float`, as today |
| Presentation copies | The existing guarded half-float conversion (`crates/layer-render-wgpu/src/scene/scale/half.wgsl`) |

Reduced levels average premultiplied values, so they can't be stored straight.
Exact queries, export and idle refinement read authored tiles, so display
precision never reaches a file. Editing restores working RGBA32F tiles from
authored tiles too, never from display data; that conversion is charged to the
work arbiter like any upload. Shared recipes and caches are keyed by working
colour space, depth, blend space and HDR encoding as well as by device.

## Composition

### Today

`stack::compose` builds one expression for exact and display composition.
Exact tiles fold each unclipped Normal run in one pass per 16 inputs, reading
8-bit tiles in their native samples (`scene/fold.rs`;
`normal_runs_fold_each_cell_in_a_pass_per_sixteen_inputs_to_the_per_layer_arithmetic`
in `crates/layer-render-wgpu/src/scene/fold_tests.rs`).
Unclipped Normal runs become balanced `over` trees; masks, opacity, other blend
modes, clipping and effects are expression boundaries. The display graph splits
the stack at the working layer into two halves, everything below it and
everything above it, and caches only those. An edit to that layer recomposes
each touched cell from the two halves and the layer, whatever the layer count
(`pivot_halves_bound_edit_recomposition_independently_of_layer_count_and_preserve_untouched_regions`
in `crates/layer-render-wgpu/src/scene/scale/tests.rs`).
Non-Normal boundaries chain, so a target under k boundaries recomposes at least
k nodes.
Native evaluation and exact idle refinement get no branch budget and walk every
layer for each repaired page. Each source also keeps its own reduced window. The
vector split keeps cached images above and below a moving selection, and rejects
backdrop-dependent blends.

### End state: pivot on the edit target

When a layer becomes the edit target (a stroke, transform or filter on it, or
the selection of a painting tool), the existing graph reassociates the
target's enclosing run around it into **below**, **target** and **above**, and
gives those branches cache priority. This is the same graph and the same branch
cache, not a second cache: ownership of valid branch pages transfers, nothing is
duplicated, and pages that aren't rebuilt yet render through the current
expression.

- **Below** is the backdrop the target blends onto: the composite of everything
  beneath it in its isolation context. Any blend mode is allowed; it is only the
  result.
- **Above** is split into segments. A segment of layers whose blend is *proved*
  affine in its backdrop collapses into a cached operator; the rest stay live.

Writing the premultiplied composite as `co = a·cd + b·αd + c` and
`αo = (1 − αs)·αd + αs`, a layer is affine in its backdrop when its blend
function is affine in the backdrop colour for each source pixel, over the
backdrop values that can actually reach it:

| Affine for any backdrop | Affine only with a domain proof | Not affine: live |
| --- | --- | --- |
| Normal, Multiply | Hard Light and Exclusion: they clamp the backdrop to [0, 1], and an extended-range effect below can exceed it | Overlay, Soft Light (piecewise in the backdrop) |
| Screen in 8- and 16-bit documents (unclamped `s + d − s·d`) | Divide in float documents: affine, but coefficients grow as the source nears zero | Darken, Lighten, Pin Light, Difference |
| Add in float documents | | Color Burn, Color Dodge, Vivid Light; Divide in 8- and 16-bit documents |
| Any of these with a layer mask and opacity | | Linear Burn, Linear Light, Subtract, Hard Mix, Add in 8- and 16-bit documents, Screen in float documents (clamped) |
| | | Hue, Saturation, Color, Luminosity (non-separable); adjustments; spatial filters |

The algebra holds in either blend space, because the perceptual composite stores
encoded premultiplied values and the blend formulas act on those. A domain proof
comes from the expression: if nothing between the document's sources and the
segment can leave [0, 1], the clamped modes join the affine column.

Composed affine maps stay affine, so each proved segment collapses into one
operator:

- **Normal only:** one premultiplied image (`b = 0`, `a = 1 − αs`), which is the
  existing `over` associativity.
- **Mixed, over a proved opaque backdrop:** a multiply image and an add image,
  `co = A ⊙ cd + C`. Opacity is proved per segment: an opaque Paper or Fill at
  the bottom of the same isolation context, with no alpha-changing step between.
  Paper keeps its place in the expression whenever a backdrop-dependent layer
  sits above it (`crates/layer-core/src/paper.rs`). Inside an isolated group,
  or after a filter that changes alpha, the backdrop isn't opaque.
- **Mixed, otherwise:** three images, adding the `b·αd` term.

Operator images use half floats like other display data, and RGBA32F when the
segment is extended.

**What stays live, and what it costs.** Live layers above the target are
evaluated every frame over the damaged region. That includes their passes,
not only their reads: a masked Pass Through fade (difference, mask, sum), a
clipped member composing onto its base before the base joins the outer stack,
an attached effect after its owner's mask, and a spatial filter with its halo and
its own intermediate targets. The order owner mask → attached effects → clipping
→ base blend is preserved exactly. A transform whose dependencies can't be
expressed as a static below and above (attached spatial effects on the target,
clipping members) uses the current expression instead, as the vector split
does today.

**Per-frame cost while painting**, per damaged texel, for a proved segment chain
in one fused pass:

```text
reads  = 1 (below) + target + operator images (1–3 per segment) + live layers
writes = 1 root page, plus the intermediate targets of live multi-pass steps
```

A 32-layer Normal stack goes from about ten reads and five intermediate writes
with balanced branches to three reads and one write. That model covers eligible
segments only; masked groups, spatial filters and clipping add their own passes
and must be measured, not extrapolated.

**Memory.** Pivot images are admitted from the graph's branch allowance like any
other branch: window-sized, at most 131 MB each in RGBA16F at 2560 × 1600 just
before a level switch. An isolated group holding the target adds a below and an
above per nesting level, and each operator segment adds its images; whatever
doesn't fit falls back to the current expression. Per-source reduced windows of
other layers move to Warm only once no fallback reads them.

**Building a pivot.** Reuse valid branch pages; build the rest in page batches
nearest the pointer first, inside the frame's work budget. A newer target
cancels an unfinished build. Fallback inputs stay resident until their
replacement pages are usable, so a fast run of layer switches never starts a
fresh decode for the fallback. O(log N) construction applies to eligible Normal
subtrees with valid branches; cold, masked or mixed stacks build from leaves.

**Rollout.** Normal-only reassociation and cache priority come first. Mixed
operators are admitted only where measurements on Mali and Adreno show that
build cost, reuse and bytes moved beat the current graph, not read counts alone.

**Exactness.** Pivot images and operators are display data. Exact queries,
export and idle refinement evaluate the full stack natively, as today.

### Navigation

Panning and zooming don't edit, so they read the root window, the adjacent
level, the overview and the composite page cache. New pages compose from all
contributing layers at the display level, which is O(N) per new texel: the same
as today, but budgeted per frame. Panning back reads cached pages, one stream.
On spilled documents the composite page cache is what keeps panning to one disk
stream.

## Frame paths

Each frame does at most what its budget allows; the rest waits for the next
frame or for idle.

**One work arbiter.** Today canonical object work (2²³ taps idle; at most
2²⁰ while the view moves, halved after a moving frame that misses its interval
and grown by an eighth after one that meets it; one unit while the frames in
flight hold more than an interval of best-effort GPU work), mip preparation
(2 or 32 steps), exact refinement (16 or 4 pages),
uploads and readbacks each keep their own allowance, and camera motion is not
"input" to the canonical pause. In the end state one arbiter charges every kind
of preparation, composition, upload, readback and retirement against a single
per-frame budget. It keeps a reserve for fresh input: after a pen-down or a
camera change, no further speculative work is submitted until that input's frame
is encoded. Work already submitted is bounded, so it delays resumed input by at
most the one extra frame the targets allow; a timestamp can't recall it. Costs
start from conservative per-page and per-tap estimates and adapt from GPU
timestamps where devices report them. The arbiter keeps today's guards:
refinement only while the camera, artwork and Navigator are unchanged, readback
yielding to presentation, and at most one extra frame of delay when input
resumes ([performance targets](../PERFORMANCE_TARGETS.md)). Priority order:
Pinned, Edit-ready, Visible, Ahead, then idle work.

**Finer detail while zooming.** A pinch that crosses into a finer display level
builds that level during the gesture, so detail sharpens while the painter zooms.
Holding the build until the fingers stop is not acceptable. On a freshly opened
photo that build keeps pinch below the tier rate. On 2026-12-14, debug APKs
with build trace instants ran 5 s rapid `GateInput pinch` contacts. Fresh
drawings reached these moving frames/s:

| Device | Building finer levels | Finer levels held while the camera moves |
| --- | --- | --- |
| Wacom MovinkPad Pro 14 | 106.11 | 118.25 |
| Wacom MovinkPad 11 | 81.31 | 89.69 |
| Huion Kamvas Pad 12 | 76.08 | 86.75 |
| Samsung Galaxy Tab S7 | 107.33 | 118.26 |

Where the frames go:

| Device | Cause |
| --- | --- |
| Wacom MovinkPad Pro 14, 61 MP | Each crossing into level 1 allocates a new full-bounds window of about 120 MB on the render thread, stalling it 21–53 ms. A reversal retires the partly built level, so the next crossing allocates again |
| Samsung Galaxy Tab S7, 24 MP | Retention prices two pages for every visible cell of the pyramid below the new level, 96 MiB more at level 1. The coarse level is released and recomposed on the way back |
| Wacom MovinkPad 11 and Huion Kamvas Pad 12, 24 MP | A frame that composes one 256² cell takes a median 14.2 and 15.1 ms of service against an 11.1 ms interval |
| 12.9-inch second-generation iPad Pro, 60 MP | Every entry into the cropped level 0 coincides with gaps of 25 ms or more |

The arbiter therefore:

- **Admits by time.** Optional display work (cell composition, source uploads
  and their drains, copies, write-back and window allocation) is admitted by the
  time left before the frame's deadline on the CPU and the GPU. It never runs by
  a fixed count. Unit costs come from delayed timestamp queries and presentation
  feedback, without waiting.
- **Keeps detail moving.** Detail keeps advancing during motion. Where one cell
  does not fit in a moving frame's spare time, as on the mid tier, the work is
  split smaller or a bounded share of frames goes to detail.
- **Allocates off the frame path.** Windows are allocated off the frame path,
  and the current cover stays until the new window is ready. Today a failed
  window acquisition drops the previous level.
- **Keeps partial levels.** A partly built full-bounds level stays beside the
  complete one across a zoom reversal while memory allows. A return resumes it
  with its written cells, judging coverage from the committed cells.
- **Prices the next step.** Retention is priced by the cost of keeping valid
  cover and making the next visible step, counting resident storage once. It is
  no longer priced by the whole pyramid below the new level.

| Motion | Per frame | Fallback when work isn't ready |
| --- | --- | --- |
| Pan | Copy window overlap; compose new pages from resident tiles within budget; schedule reads for the ring ahead | Overview or adjacent level, resampled |
| Pinch or level crossing | Present the old level resampled; compose new-level pages nearest the view centre | Old level, then overview |
| Navigator jump | Same as a level crossing, at the new position | Overview |
| Paint | Brush dabs into working tiles; recompose damaged root pages from the pivot | Balanced-branch graph until the pivot is built |
| Transform drag | Resample the target's pyramid over below and above composites | Coarser level of the target |
| Layer change | Present the root; prewarm the Edit-ready set, then build the new pivot | Root as it is |
| Tab switch | Present the incoming drawing's retained root; resume its scene | Its overview, then refinement as after a Navigator jump |
| Idle | Exact refinement, mip and pivot completion, derived-cache writes, write-behind; progress presents at most every 50 ms and the finished picture at once | — |

**Rules for every frame:**

- No allocation larger than a page, no eviction of Pinned or Visible data, and no
  call that can block on IO or a lock held by a worker.
- Uploads per frame stay under the arbiter's transfer budget: about 1 ms of
  link time, 8 MB over a laptop's PCIe link. On unified devices the same budget
  counts decode, copy and conversion traffic in DRAM, which competes with the
  GPU's own bandwidth. Larger uploads are split across frames.
- Trimming and texture destruction happen after presentation, batched behind
  submission completion.
- Bind groups belong to long-lived pages, so pool reuse creates none, and the
  page count is bounded and trimmed. On D3D12 each retained bind group with
  samplers still owns a 64 KiB sampler-index buffer; removing those needs a
  sampler-free binding layout or a backend change, measured separately.

## Tab switches

A tab switch should feel like flipping a page: the other drawing appears on the
next frame and takes a stroke right away.

### Today

Every host rebuilds the incoming drawing's GPU state on every switch, and most
wait for slow work first:

| Host | Before the switch | At the switch |
| --- | --- | --- |
| Linux | Blocks input; waits until the outgoing drawing is idle, for every pending tile capture including undo and redo, and for the recovery writer | Stops and joins the outgoing render thread on the UI thread, creates a new render worker with a new GPU device, so every shader recipe, the decoded-tile cache, scene, mips and display levels start empty; waits for parked-tab spill writes before input resumes |
| Windows | Waits until the outgoing drawing is idle; an unfinished spill refuses the switch | Keeps the device, drops the outgoing renderer and builds a fresh one on a worker (`crates/layer-host/src/window.rs`) |
| Android | Blocks input; waits for the recovery capture | As Windows, then waits for spill writes before input resumes |
| Apple | Waits for the recovery flush | Spills parked drawings, then drops and rebuilds the renderer |
| Web | Blocks input; waits for spill writes, then for every tile of the incoming drawing to load from OPFS | Drops the renderer and builds a fresh one on the same device |

The incoming drawing then restores its rasters, builds mips from every level-0
tile and composes its display before its first artwork frame, and brush
readiness gates its first dab.

Measured on Linux (RTX PRO 6000, 2560 × 1600, 2026-11-01) between two drawings
of the same kind, from the switch request to the first presented artwork:

| Drawings | First switch | Later switches |
| --- | --- | --- |
| 4248 × 2832, ten painted layers | 10.5 s | 1.15–1.31 s |
| 4216 × 3016, eight photos and a painted layer | 10.6 s | 1.74–1.84 s |
| 9504 × 6336, one photo and a painted layer | 8.6 s | 1.37–2.23 s |

The first switch waits 6.6–8.6 s for the outgoing drawing's first recovery
checkpoint and about 0.3 s for spill writes. Every later switch spends 1.1–1.7 s
rebuilding the incoming drawing on a new device and renderer. Joining the old
render thread freezes the UI for 95–150 ms, up to 330 ms. In the eight-photo
drawing, object work never settles after a switch: the source cache churns
about 750 tiles a second, the same starvation as in milestone 1.

### End state

- **One device per process.** Every window and drawing shares one GPU device and
  one set of compiled recipes; the decoded-tile cache and other device-level
  caches live under the shared budget. The adapter is chosen once, compatible
  with every surface the process presents to; a window on a display that adapter
  can't present to gets its own device, with its own VRAM budget and recipes,
  under the same RAM ledger.
- **Parked drawings keep their scenes.** Switching away parks the renderer state
  with the drawing instead of dropping it: the presented root window, overview,
  branch images, mips and source windows stay resident as Warm, ordered by last
  use behind the active drawing. Under pressure their pages are evicted like any
  other Warm data; nothing is destroyed just because a tab changed. Parking
  cancels the drawing's speculative decode, mip and refinement work, so it can't
  delay the incoming drawing's first dab; its captures and recovery writes
  continue.
- **The switch waits for nothing slow.** It needs only the outgoing drawing's
  input to end, as today an open stroke commits or cancels, and its accepted
  captures to be owned: by the backing barrier while renderers are dropped
  (milestone 1), and by capture leases that survive with the parked renderer
  once renderers are kept (milestone 2). Recovery writes and spills keep running
  in the background. Activation requests an ordinary checkpoint of every drawing,
  including parked sessions; parked artwork does not change between checkpoints.
  Once the session store exists a checkpoint writes only metadata, because tiles
  are already on disk. No host awaits a disk write, a recovery flush or a tile
  load before showing the incoming drawing, and none joins a render thread or
  destroys GPU resources on the UI thread; retirement runs on a worker,
  independently of attaching the incoming renderer.
- **Background work yields to the active drawing.** Capture transfers,
  retirement, recovery writes and spills from every parked or retiring renderer
  share one device-wide priority with the active drawing's frames: they submit
  only while presentation and fresh input are served, with bounded transfer sizes
  and bounded CPU and IO concurrency. Spill and write-behind snapshot their
  payloads under a short lock and do their IO without holding it, so readiness
  and accounting never wait on a disk write.
- **Late completions stay with their drawing.** Every background job is fenced by
  its drawing and generation: a capture finishing after the painter switched
  back, undid, redid or closed the tab updates only the drawing it belongs to,
  and closing a tab or window hands its remaining jobs to a retirement owner
  that finishes or fails them under the existing failure rules.
- **The incoming drawing presents at once.** A warm drawing presents its retained
  root on the next frame with no composition. A drawing whose pages were evicted
  presents its overview, a ≤ 1 MP image per drawing kept in RAM like a tab
  thumbnail, and refines like a Navigator jump, Edit-ready first.
- **Input follows readiness, not the switch.** Input unblocks as soon as the
  incoming renderer is attached; a dab waits only for its own neighbourhood, as
  everywhere else. Shaders compiled for any drawing serve every drawing; a brush
  never used in this process still compiles once.

A parked scene costs at most a few window-sized images plus its caches; the
budget evicts the oldest parked scenes first, so ten open tabs on a tight device
behave like ten cold tabs, never like a failed switch.

## Discrete and unified memory

The architecture is shared. A `MemoryTopology` chosen at startup from the
existing probes supplies the parameters.

| | Discrete GPU | Unified memory |
| --- | --- | --- |
| Pools | VRAM and RAM, budgeted separately | One pool for CPU and GPU |
| Scarce resource | VRAM | The pool |
| Occupancy target | 80 % of the driver budget | The RAM formula, GPU included |
| RAM for tiles | Durable tiles in the page cache, a small hot set in Capy's heap; re-uploading a tile is cheap over PCIe (not yet measured) | The same, but GPU allocations share the pool, and never a decoded CPU copy of a tile already on the GPU |
| Upload | Decode into the mapped upload ring, copy over PCIe | Decode into the upload ring; the copy stays in DRAM |
| Spill trigger | RAM pressure | Any pressure |
| Over budget | Windows quietly demotes to shared memory; Linux drivers fail the allocation | The OS ends the app |

Classification: Vulkan `INTEGRATED_GPU` with a device-local, host-visible memory
type (as `crates/layer-render-wgpu/src/display_memory.rs` checks today), Metal
`hasUnifiedMemory`, and DXGI `UMA` from `D3D12_FEATURE_DATA_ARCHITECTURE`. The
web host is treated as unified, the safer assumption.

## Failure handling

- **GPU allocation fails:** drop Visible pages outside the current window and
  Warm data, lower the VRAM budget by a quarter, and continue with coarser levels.
- **Device lost:** every active and parked scene on that device is invalid;
  pending captures resolve under their existing failure rules. The focused
  drawing rebuilds first at half the budget; parked drawings rebuild only when
  shown, never all at once.
- **Disk full:** keep new tiles in RAM, stop write-behind, and show the scratch
  disk message. Never drop authored data.
- **Slow or busy disk:** the frame keeps presenting coarser levels while reads
  catch up; background writes stay at low I/O priority behind reads.

## Milestones

Four milestones. Each ships alone, and so does each numbered step inside it,
with windowless tests and frame-rate, latency and memory rows against a matched
control on the tier devices.

1. **Stop the worst lag.** Fixes issue #24 and the slowest tab switches.
   1. Scratch slots become leases released on every return path, with a pool
      cap and idle trimming; source slots are reserved before mips; the coarser
      level stays on screen while object work defers; bind groups are owned by
      pages. Test: repeated deferred frames over many image layers keep the pool
      bounded and the view presentable.
   2. Spill IO outside the `Bytes` lock. Test: a stalled writer never blocks
      readiness or accounting. While switches keep the backing barrier and
      drop the outgoing renderer, no other drawing's captures run during
      painting, so device-wide priority waits for milestone 2.
   3. Tab switches stop waiting for recovery writes, spills and the outgoing
      render thread: activation requests an ordinary checkpoint of every tab,
      including parked drawings, and retires the renderer on a worker. The backing
      barrier stays. Native windows share one process GPU device and factory
      recipes; Web retains its factory in each canvas and worker context. Tests: a
      switch with a recovery write and a spill pending presents the incoming
      drawing without waiting; an edit made just before a switch is restored
      after a crash once its background recovery write is durable.
   4. Basic memory rows in the Stats panel from OS and driver queries. Test:
      the rows match an external measurement with the same definition. The
      persistent Vulkan pipeline cache follows milestone 1 as its own change:
      output identical with an absent, stale, truncated or corrupt cache, and
      pipeline-ready and first-brush times improving on Android, or it waits.
   5. Recovery writes packs with batched commits instead of one synced file per
      tile, still reading the old layout, with per-pack extents, one writer per
      store and the separate namespace. Tests: a checkpoint's syncs scale with
      the packs it touches, not its tiles; fault injection at every write,
      sync, rename, directory and head boundary and at a full disk recovers the
      last good generation; the full upgrade and downgrade cycle against each
      released layout keeps the newest artwork; checkpoint duration and the
      moving frames and first dab around it are recorded.
2. **One budget and warm tabs.**
   1. The process-wide budget manager: ledger with pinned debt, pool budgets,
      host queries and pressure signals, the internal limit override, the
      admission refusal rule, and eager-not-greedy rules for today's caches. It
      replaces the fixed cache constants, the 512 MiB asset limit (a budget check
      until milestone 3) and the 64 MiB parked-tab budget. Tests: simulated
      budgets, limits and signals give the expected shares and trims across
      several windows; lowering the limit mid-stroke loses nothing and drops no
      frame; with the allowance full and the painter navigating, the debt
      drains and the next stroke is admitted; a growing stroke under pressure
      and disk full commits everything painted.
   2. One per-frame work arbiter with a fresh-input reserve, absorbing today's
      separate tap, step and page allowances. Test: queued speculative work
      never delays a pen-down past one frame.
   3. Warm tabs: parked drawings keep their renderer state under the budget,
      with one device-wide submission priority and aggregate admission for
      pending captures and retiring renderers (captures from another drawing
      never delay a pen-down past one frame), capture leases replacing the
      backing barrier, parked speculative work
      cancelled, and late completions fenced by drawing and generation; hidden
      windows give memory back; the ledger's rows in the Stats panel. Tests: a
      warm switch composes no pages and presents on the next frame; switching
      back mid-capture, undo, redo and closing either tab keep every edit;
      hiding a window during a capture keeps every edit, and showing it presents
      at once.
   4. Half-float display data, with extended effects, float sources, their
      downstream nodes and the input ancestry of extended effects in RGBA32F.
      Test: display stays within a small tolerance of exact output; Exposure
      chains and float paint beyond half range stay exact.
3. **Drawings on disk, residency by view.**
   1. The live drawing on recovery's packs: write-behind, heap copies dropped
      once durable, positional reads through the page cache with read-ahead
      hints, the IO queue and hot set, asynchronous `Disk` readiness, leases and
      compaction, and the asset limit as a disk check. Tests: crash injection at
      every compaction boundary; compaction stops within one chunk when input
      arrives and leaves hot pages cached; disk full while painting keeps every edit; a
      drawing larger than physical RAM pans without dropped frames, showing
      coarser levels where the page cache misses; first-dab latency after warm,
      evicted and cgroup-limited caches is recorded.
   2. Lazy package reads with package leases, and the embedded preview as a
      temporary first picture. Tests: missing, corrupt and stale previews; a
      late preview decode; overwriting the original, Save As, undo to an unread
      tile, and restarting recovery after removing the original.
   3. Residency by view: classes including Edit-ready and Ahead, view-ordered
      reads with cancellation and motion prediction, windowed mips, overviews,
      the derived cache, and the composite page cache replacing the complete
      hierarchy; the fallback ladder and preview tails over fallbacks; exact
      completion of canonical image-object work for any number of visible
      layers: admitted work keeps its source and result capacity until it
      completes, unstarted work runs nearest the view first, and a result
      larger than the object-result allowance is produced in bounded regions.
      Tests: 28 distinct 4216 × 3016 photos at 100 % reach exact pixels in the
      normal suite and on Linux; the blurred-object result-capacity case
      completes; a
      drawing larger than the RAM budget opens, pans, paints, undoes, switches
      tabs and saves identically to an in-memory run; resident bytes for 1, 28
      and 100 layers stay within the same bound; with reads delayed or failing,
      frames keep presenting fallback pixels and strokes end exact.
   4. Streaming decoders, the predictive photo codec and deduplicated imports,
      each gated on its own measurements.
4. **Pivot composition.** Normal-only reassociation and branch-cache priority
   around the edit target inside the existing graph, with cancellation and
   fallback retention. Then, only where Mali and Adreno measurements show fewer
   bytes moved, proved affine operators and nested groups. Test: every blend mode
   stays within the display tolerance of the exact path, including clamped modes
   over extended backdrops; reads per damaged texel don't grow with layer count
   for eligible stacks.

## Performance gates

Add rows to each tier's table: pan, pinch and Navigator jump on the tier canvas
with 1, 8 and 28 layers, cold and warm; painting on the bottom, middle and top
layer of a 28-layer stack, at 100 % and reduced zoom; rapid layer switches while
painting; and a document twice the RAM budget, spilled. Each row must hold the
tier rate on frames where something moves, with the same refinement completion
limits as today.

Pinch rows run on a freshly opened drawing as well as a warm one. With the same
work, moving optional work into spare time makes detail arrive later. Detail is
therefore gated on three things:

- the same gesture does no more detail work than before;
- finer detail advances within a bounded number of moving frames while the view
  stays at a level;
- detail throughput once motion stops is no lower than before.

Each row reports the time to the first finer detail, and from lift to full
detail, beside the rate. Both come from the displayed coverage at the view's
level.

Latency rows sit beside them: first dab after a layer change, a tool change, a
Navigator jump and a lazy open, cold and warm; and pan → stroke and pinch →
stroke, where resumed input may wait at most one extra frame.

Tab switch rows on every host: between two tier-canvas drawings with 10 and 28
layers, warm and after eviction, with a capture and a recovery write still
pending, and a stroke started right after the switch. A warm switch presents the
incoming drawing on the next frame and accepts a dab within two; a cold one
presents its overview on the next frame and meets the Navigator-jump latency
gates.

Checkpoint rows: duration and syncs for a first and a later checkpoint of a
28-layer drawing, and moving frames and first-dab latency while one runs.

One combined stress row per tier: many open tabs, background captures and
writes, the memory limit under pressure, and immediate painting and navigation
in the active drawing. Motion holds the tier rate and resumed input waits at most
one extra frame.

## Deferred until measured

Each of these could help, but adds a second representation or a new ownership
contract; the memory rows decide whether it is worth it, after milestone 3.

- **OS-reclaimable GPU memory.** Metal purgeable state is the first candidate;
  D3D12 eviction and Vulkan pageable memory page data rather than discard it, and
  every backend needs allocation-level isolation from active work first.
- **Single-colour tiles on the GPU.** Uniform tiles as a colour entry instead of
  a page. Once residency follows the view, a flat layer costs only its visible
  pages, and every page consumer would need the colour path.
- **GPU block compression** (BC, ASTC) for display-only Warm data.
- **Shared GPU pages** for identical tiles in duplicated layers and repeated
  imports.
- **A Preferences memory limit**, if the diagnostics show painters need one.

## Open questions

- Whether affine operators earn their extra images on the low tier, or Normal-only
  collapse is enough there.
- How much of the decoded-tile cache survives once level-0 tiles live on the GPU
  at document depth.
- Whether the composite page cache should spill to disk, or RAM is enough.
- Whether every host exposes GPU timestamp queries for unit costs. Android,
  Apple, Wayland, Windows and the web give frame deadlines, but none reports the
  GPU time left.
- Whether creating a window texture on another thread stalls submission. wgpu
  registers a new texture under the tracker lock that queue submission also takes.
- Whether a mid-tier moving frame has spare time for any useful unit of detail,
  or detail there must cost frames.
