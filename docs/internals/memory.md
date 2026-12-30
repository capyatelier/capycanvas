# Tile storage and memory

[Editor internals](README.md)

One 9504 × 6336 paint layer covers 950 tiles, which is 950 MiB on the GPU as
`RGBA32Float`. A drawing with a few such layers doesn't fit in memory, and its
undo history can be larger than the drawing. This page covers where a tile's
bytes live, what the renderer evicts and decodes, and what happens to work that
doesn't fit.

## A tile whose bytes can move

<p align="center"><img src="../assets/engine/memory-tile.svg" width="880" alt="The drawing, an undo step and a save point at the same tile. Its bytes start in a GPU page, are read back into RAM and move to disk at a checkpoint, after which the GPU page can be evicted."></p>

The drawing, its undo steps and any save in progress hold the same tile object.
Everything that identifies the pixels is immutable, and only the backing can
change:

```text
tile    = id, pixel format, length, CRC-32, mutex(backing)
backing = Memory(bytes) | Store(pack, offset) | Package(file, offset)
```

Swapping the backing in place frees the RAM copy for every owner at once. The
payload is one LZ4 block for 256 × 256 pixels. Formats above 8 bits per channel
are split into byte planes before compression, so that smooth high bytes don't
alternate with noisy low ones.

A checkpoint captures the current drawing and both undo stacks. It appends tiles
that aren't in the session store yet to pack files of up to 64 MiB, syncs the
packs, publishes the new generation and only then rebinds the tiles. Rebinding
fails unless the stored record has the tile's own length and CRC-32.

Opening a `.capy` file reads its metadata and leaves each tile as a range of the
file. The first read checks the range's CRC, and converts a deflated tile to
LZ4. While the app is idle, those tiles are copied into the session store in
steps of at most 4 MiB, which yield to input.

Bytes read from either file go through a cache that holds the reads in use plus
32 MiB. It used to ask for a fixed 256 MiB, but the operating system's page
cache already keeps the same file pages.

Parked tabs share one allowance. When their RAM copies exceed it, the least
recently used drawing is written to the store and rebound first, and the next
one follows until the total fits.

### Reading an edit back

After a stroke, the only copy of the new pixels is on the GPU. The frame that
commits the stroke quantizes each changed page to the document's pixel format in
a compute pass, and writes back into the live page the values those codes decode
to. The page is then bit-for-bit what decoding the stored tile will give, so
evicting it and loading it again changes no pixel.

The undo step is recorded without waiting for the GPU. Its tiles are promises,
each settled once with bytes or a failure. Readback follows presentation, in
chunks of 16 MiB with up to four mapped at a time, and 4 to 16 threads compress
them. New commits wait while 16 batches or more than 240 MiB are pending. An edit
above 64 MiB is captured in parts of that size, one being compressed while the
next is recorded. The promises settle only when every part is complete.

A page can be evicted only after its tile has settled. A readback therefore
never waits for memory: it is what makes its own pages evictable, so it may go
over the limit by one small window.

When the GPU device is lost, unsettled tiles fail. If the drawing refers to one,
the editor applies undo steps from the newest until every tile it refers to is
intact, and clears redo. The document, remaining history and view then attach to
a new device, which loads tiles from RAM or disk as they are needed.

## Choosing what to evict

<p align="center"><img src="../assets/engine/memory-eviction.svg" width="880" alt="Priority against evictions. The base L climbs steadily. A page that blends 80 layers is lifted each time it is used, while an identical idle page keeps its priority until L reaches it and it is evicted."></p>

The plot runs the [eviction rule](../engineering.md#eviction-by-rebuild-cost) on
room for nine pages. The two 80-layer pages start with the same priority. One is
used now and then and is lifted above `L` each time. The other survives 63
evictions of cheaper pages before `L` reaches it.

Work is counted in texels, which puts blending, filtering and decoding on one
scale:

```text
composite     texels processed by each job + 65,536 per GPU pass
reduction     65,536 per document tile covered
decoded tile  65,536
```

A composite uses the work of its last render. A reduction keeps an estimate,
because it is built region by region as tiles arrive. Measuring it instead reset
its cost with each region, and expensive photo reductions were evicted before
cheap pages.

The queue is a binary heap with lazy deletion. Using a page pushes a new entry
with a new sequence number, and entries that no longer match their page are
skipped when popped. The heap is rebuilt when it has more than four entries per
page plus 64. An evicted texture stays allocated until the GPU has finished with
it. Its bytes count as pending, so a second request doesn't evict more pages to
cover the same shortage.

### Who may take a page

Priority alone would let a prefetch evict the picture on screen. Every request
has a class, and using a page stamps it with that class and the frame number:

| Class | Work |
| --- | --- |
| Authored | The edit being drawn or committed |
| Visible | Pixels in the window |
| Fallback | Coarser stand-ins for missing pixels |
| Navigator | The overview panel |
| Prefetch | Tiles expected to be needed soon |
| Refinement | Exact pixels for an area that already shows an approximation |

No request can take a page used in this frame by its own class or a more
important one. The last three classes also can't take what a more important
class used in the previous frame. Without that second rule, optional work
evicted visible pages, the next frame rebuilt them, and the cycle repeated.

A stamp covers one or two frames, and memory pressure can arrive between frames.
What a picture shows is therefore also pinned: the picture holds a reference to
each input, and the heap holds a weak one. A page whose weak reference still
resolves is skipped, and the pin ends when the picture is dropped.

Composed screen pages use the same rule in a separate cache shared by all
windows. There, the previous frame's pages are protected like the current
frame's, and speculative pages go first and don't raise `L`. Next come pages of
windows that haven't used the cache in either frame, then pages of windows
holding more than an equal share.

### The floor image

The small pinned image of the whole drawing never competes. It is at most 512
pixels on a side and is copied or reduced from a complete picture of the drawing
in the same command buffer as a frame, so it needs no extra read of the layers.
It replaced a stand-in that was cached like any other page. That one had often
been evicted by the time a zoom needed it, and the desk color showed through.

## Decode order and prefetch

<p align="center"><img src="../assets/engine/memory-decode.svg" width="880" alt="Left, tiles in a view numbered by distance from its center, with the first three being decoded. Right, a pen stroke with its damaged tiles, and the tiles ahead of it that are requested early."></p>

A 2560 × 1600 window at 100% touches up to 88 tiles per layer, and at most three
workers decode them. Each job has a 64-bit rank, and a worker takes the lowest:

```text
rank = class << 56 | squared distance from tile center to view center
```

Ranks are recomputed when the view moves. Jobs whose requester has gone are
dropped when they reach a worker. A job whose file read hasn't finished gives up
its worker and is queued again when the bytes arrive, so slow storage doesn't
occupy decoders. The pool has `clamp(cores − 2, 1, 3)` threads at reduced
priority.

Fallback, Navigator and Prefetch decodes may hold at most six decoded tiles per
worker. With no such bound they filled memory with tiles that were evicted
before use and decoded a second time.

### Ahead of the pen

A stroke that enters a tile still on disk would have to wait for it. While a
stroke is in contact, the renderer sweeps the rectangle painted in this frame
along the pen's movement since the last one, and requests the tiles it crosses:

```text
d  = pen movement since the last frame
d' = d · (|d| + 256) / |d|                    stamp brushes: one tile further
n  = ceil(max(|d'x|, |d'y|) / 256)
request tiles under rect + d' · i / n         i = 0 … n
```

Other brushes use `d`, and watercolor adds the neighboring tiles its simulation
reads. These requests are Prefetch until a frame needs the tile, which raises
the queued job to Visible instead of starting another. The prediction is a
straight line, so a sharp turn wastes the tiles ahead of it.

## Waiting for room

<p align="center"><img src="../assets/engine/memory-wait.svg" width="880" alt="Left, a request is refused, sleeps while two evicted pages drain, and is admitted on one wake. Right, a stroke takes the part of the display's reserve that is idle, leaving one unit."></p>

Evicting doesn't make room at once, because the GPU may still be reading the
texture. Work that simply retried on the next frame kept the renderer drawing
frames that made no progress, and each attempt searched the whole heap.

A refused request gets one search instead. The pages it evicts join a batch, and
the batch wakes its listeners once, when the last texture is released. The
request then tries again without searching. If it is refused a second time, it
sleeps until enough bytes in the pool that refused it are free or evictable. An
Authored or Visible request with no release to wait for fails immediately.

Optional work also has a lower ceiling:

```text
Authored, Visible, Fallback       limit
Navigator, Prefetch, Refinement   min(limit, grant + retiring) − floor
```

The floor is what the display needs to finish the visible picture one unit at a
time, so optional work can't fill the memory that would complete it. Retiring
bytes, counted up to the size of the floor, are evicted textures the GPU hasn't
released.

### The stroke lane

A stroke needs room for its paint pages and for the screen pages that show them,
and these belong to two pools. When each was admitted separately, a stroke could
hold back the display while waiting for bytes the display had reserved for work
that was being held back. Both are admitted together or not at all.

A stroke that doesn't fit first evicts optional screen pages. It then borrows
the reserve the display isn't using, except for one unit, and gives it back when
its paint pages are released. While the stroke waits, no new display work is
admitted.

While any of our own memory is still being released, the stroke waits and tries
again each time. When nothing is left to release, it may raise the process limit
to `ours + last sample − reserve`: the band and the slow climb are only for
caches. If that isn't enough either, it waits for two more memory samples and
then ends. The part
already drawn is committed as an undo step, and a stroke with nothing drawn is
withdrawn. The painter sees one message.

## One limit, many owners

<p align="center"><img src="../assets/engine/memory-budget.svg" width="880" alt="Left, the process limit ignores one low reading of free memory, drops when low readings persist and climbs back in steps. Right, pinned owners get all they ask for, visible owners split the rest with an equal cap, and warm owners get nothing."></p>

The [starting share](../engineering.md#one-budget-for-two-kinds-of-hardware) of
RAM is a ceiling. The limit follows the free memory the operating system
reports, sampled once a second:

```text
reserve = the system's low-memory threshold,
          or max(10% of RAM, 1 GiB), on tablets max(15%, 768 MiB)
band    = reserve / 4
target  = min(share, ours + max(last 3 samples) − reserve − band)
```

- A target below 90% of the limit takes effect immediately.
- Three samples below the reserve, or a pressure signal from the system, cut the
  limit once to at most 75%. It can then only follow the target down until the
  pressure ends.
- Growth is at most 10% every 5 seconds, and only while the lowest of the three
  samples is above reserve + band.
- A failed GPU allocation halves the limit.
- The limit never goes below 384 MiB.

An earlier controller halved the limit on one low sample. Ordinary noise in free
memory then kept emptying and refilling a full cache. Taking the highest of
three samples ignores a single dip and reacts up to two seconds later to a real
one.

The limit is divided by class. Document pixels and undo history are Pinned. The
display, paint pages, uploads and decoded samples are Visible. Parked tabs and
the file cache are Warm. Within a class, max-min fairness is computed by
water-filling:

```text
while bytes remain and some request is unmet:
    share = remaining / unmet requests
    give each unmet request min(what it lacks, share)
```

Whatever is left after the three classes goes to optional demand by the same
rule. A larger grant isn't issued until its bytes have left the previous owner,
so two owners never count on the same memory while an eviction is in flight.

GPU allocators reserve blocks larger than the textures in them. The difference
between the bytes reserved and the bytes owners report is charged to the device.
A discrete card's own pool is limited to 80% of the budget its driver reports,
or half its memory when there is no report, minus what other processes use.

## Undo history

Undo gets a quarter of the process limit, between 512 MiB and 2 GiB, and at most
256 steps in each direction. A step is charged only for objects that neither the
current drawing nor a newer step already holds. A tile rebound to disk costs
only its 96-byte map entry, so checkpoints make room for more history. A tile
still being read back is charged at LZ4's worst-case size.

Trimming drops the oldest steps and always keeps the newest in each direction.
An edit whose own step wouldn't fit the budget is refused before it changes the
drawing.

## Where the code is

| Part | Files |
| --- | --- |
| Tile, backing, compression | [raster.rs](../../crates/layer-core/src/raster.rs), [raster_storage.rs](../../crates/layer-core/src/raster_storage.rs), [raster/compression.rs](../../crates/layer-core/src/raster/compression.rs) |
| Session store and package ranges | [package/session_store.rs](../../crates/layer-core/src/package/session_store.rs), [package/lease.rs](../../crates/layer-core/src/package/lease.rs) |
| File read cache | [tile_io.rs](../../crates/layer-core/src/tile_io.rs) |
| Parked tabs | [document_sessions/pressure.rs](../../crates/layer-ui/src/document_sessions/pressure.rs), [session_stores.rs](../../crates/layer-host/src/session_stores.rs) |
| Quantizing and readback | [native_tiles.rs](../../crates/layer-render-wgpu/src/native_tiles.rs), [raster/native_edit.rs](../../crates/layer-render-wgpu/src/raster/native_edit.rs), [raster.rs](../../crates/layer-render-wgpu/src/raster.rs) |
| Eviction, classes, refusals | [residency/](../../crates/layer-render-wgpu/src/residency/), [raster/residency.rs](../../crates/layer-render-wgpu/src/raster/residency.rs) |
| Screen pages, floor, stroke prefetch | [scene/scale/pages.rs](../../crates/layer-render-wgpu/src/scene/scale/pages.rs), [floor.rs](../../crates/layer-render-wgpu/src/scene/scale/floor.rs), [contact.rs](../../crates/layer-render-wgpu/src/scene/scale/contact.rs) |
| Decode pool | [object_image_mips.rs](../../crates/layer-render-wgpu/src/object_image_mips.rs) |
| Waiting and the stroke lane | [frame_demand.rs](../../crates/layer-render-wgpu/src/frame_demand.rs), [memory.rs](../../crates/layer-render-wgpu/src/memory.rs) |
| Process limit and shares | [memory_budget.rs](../../crates/layer-core/src/memory_budget.rs) |
| Undo budget | [history_budget.rs](../../crates/layer-core/src/history_budget.rs), [lib.rs](../../crates/layer-core/src/lib.rs) |
