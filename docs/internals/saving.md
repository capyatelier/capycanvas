# Saving, history and crash recovery

[Editor internals](README.md)

A drawing in progress is its layers plus up to 256 undo and 256 redo steps.
While it changes, the app records all of it in a private store about every two
seconds, adding only the tiles that are new. The process can be killed, or the
power can go, in the middle of any of those writes, and the artist keeps drawing
through them. This page covers how a checkpoint is written and found again, what
an undo step holds, and how a `.capy` file is laid out. [Tile storage and
memory](memory.md) covers the tiles themselves.

## A checkpoint that can be cut anywhere

<p align="center"><img src="../assets/engine/saving-commit.svg" width="880" alt="The disk after a crash while writing packs, the generation file or the head slot, and after a complete checkpoint. In the first three cases the head slot numbered 42 is still valid and leads to complete data. In the last, slot 43 does."></p>

Each column is the disk after a crash at a different point. Blue is what the
next start opens. Orange is new data that nothing valid refers to yet.

A checkpoint writes three kinds of files and syncs each before starting the
next:

```text
packs/<id>.bin          compressed tiles and other resources
generations/<id>.json   layers, undo and redo states, where each resource is
head.0, head.1          which generation is current
```

The head is a double-buffered root pointer in two slots of 2,048 bytes:

```text
slot    = "CAPYSH01" | sequence u64 | length u32 | CRC-32 u32 | JSON | zeros
JSON    = current {id, SHA-256},  previous {id, SHA-256}
number  = sequence mod 2
```

The next sequence number always falls on the older slot, so the newest valid
head is never the one being overwritten. A slot that was cut short fails its
CRC. The reader takes the highest sequence that passes.

Replacing a single head file by a rename would also be atomic, but the store has
to run on browser storage as well. Slots need only a write and a flush, so
native and web builds publish the same way.

Packs are append-only and hold up to 64 MiB, or one larger resource. New data
goes after the actual end of the file, not after the length the last generation
recorded, so whatever an interrupted append left behind is skipped and never
overwritten. Within a checkpoint, tiles are sorted by layer, row and column,
which keeps neighbors on the canvas close together in the file. With a file for
each tile, every tile would need its own sync. In our test drawing the first
checkpoint took 2,018 syncs that way, and takes 3 with packs.

A tile is appended once, and later generations only repeat its location. If a
different tile object arrives with an id that is already stored, the bytes are
compared before the stored copy is reused.

### Finding the newest complete state

The next start follows the chain down from the head and checks every link:

- the CRC-32 of the head slot,
- the SHA-256 of the generation file,
- that each pack is at least as long as the generation says, and each resource
  lies inside that length,
- the CRC-32 of every tile in the drawing and its history.

Only when all of them pass does the drawing go on in this store. The last check
reads all the tiles back from disk. Checking each tile at its first use would be
cheaper, but by then the damaged drawing would be open and its checkpoints would
replace the previous generation, which may be intact.

If one of them fails, the store stays as it is and the start offers a copy. It
reads the picture of the newest generation without its history, then the previous
generation, then the newest picture with its damaged tiles left blank, and offers
the first that can be read.

A generation in a format this version doesn't know isn't treated as damage.
Opening stops there, because a copy of an older one would silently drop newer
work.

A valid head may still not be durable. If only the app crashed, the next start
can read a head that exists in the operating system's cache and not yet on the
disk. If the store trusted it and deleted the files that only the older head
needs, a power cut could still lose both. Opening a store therefore syncs the
newest slot again before anything is deleted. If that fails, the sequence number
steps back by one, which sends the next head to the same slot, and no file is
deleted until a head has been confirmed.

The list of open drawings is a separate file. A new drawing is added to it
before its first checkpoint, so a finished checkpoint always belongs to a
drawing the next start knows about.

### Reclaiming space in packs

A pack with one live tile left in it can't be deleted. Copying its live part
somewhere else frees the rest:

```text
start  when  dead > total / 4,  or  dead > 256 MiB,  or  free space < 72 MiB
pack   with the highest dead / live,  where  live < dead  and  dead ≥ 16 MiB
```

Requiring `live < dead` means a copy always writes less than it frees. Copying
runs in steps of at most 4 MiB, each after two seconds without input, and new
input stops a step. The copied ranges are checked against their CRCs and synced.
Both generations are then rewritten with the new offsets and published in the
order above. Tiles in memory refer to a shared location object, which is
redirected in place. The old pack is deleted when its last reader is done with
it.

### In the browser

The store is written against a small file interface: open, list, remove, read,
write and flush. On native systems a flush is `fdatasync`, `F_FULLFSYNC` on
Apple systems, or a full file sync on Windows. In the browser, a worker holds
synchronous access handles in the origin private file system and calls their
`flush()`. The formats, the write order and the recovery code are shared.

## Capturing while the pen moves

<p align="center"><img src="../assets/engine/saving-capture.svg" width="880" alt="A capture is taken after an orange stroke. The store waits for that stroke's readback and writes it while a blue stroke is being drawn. The blue stroke goes into the next capture."></p>

A checkpoint can include hundreds of tiles, and the newest ones may still be on
their way back from the GPU. None of that may hold up a stroke.

A checkpoint is due once something has changed and two seconds have passed since
the last one finished. None is captured while a stroke is in contact. The
capture runs on the thread that owns the editor and copies references: the layer
records, both history stacks, and one pointer per layer to its tile map. Maps
and tiles never change, so a stroke drawn a moment later builds a new map that
the capture doesn't contain.

The rest happens on a store worker. It waits for tiles that are still [being
read back](memory.md#reading-an-edit-back), then encodes and writes. If a
readback hasn't arrived after 30 seconds, the checkpoint fails and the previous
one stays current. Each drawing has one operation running at a time, and a newer
capture replaces one that is still waiting to start. A finished write confirms
only the state it captured, so edits made during it lead to another checkpoint.
After a `.capy` file is opened, checkpoints wait until its tiles have been
copied into the store.

When only the view or the file details changed, nothing needs encoding. The
store takes the last generation's JSON, replaces its `metadata` value as text,
and publishes the result without opening a pack.

A manual save uses the same kind of capture without the history. Wet watercolor
needs one step more, because a flowing wash has no final pixels. The save asks
for the wash as it stands once the input received so far has been applied, waits
until its tiles are in RAM, and stores those. On the canvas the wash stays wet.

## Undo as a swap

<p align="center"><img src="../assets/engine/saving-undo.svg" width="880" alt="Before undo, the layer holds the newest tile map and the undo stack holds two older ones. After undo, the layer holds the previous map, the newest one is the redo step, and the three tiles that differ are outlined."></p>

Copying a layer of 950 tiles for each of 256 steps would store 243,200 tiles.
Most of them would be equal, because a stroke changes a few.

A layer's pixels are one pointer to an immutable revision, which maps a plane
and a tile position to a tile. A stroke copies the map, one pointer per tile,
and replaces the entries it painted. Applying an edit returns the edit that
reverses it:

```text
apply(SetRaster(layer, r)):
    swap(layer.revision, r)
    return SetRaster(layer, r)          r is now the displaced revision
```

Undo applies the newest step and puts what it returns on the redo stack. Redo
does the same in the other direction. No stroke is replayed and no pixels are
copied. Changes to layer settings, effects, vector objects and selections work
the same way, with the replaced record in place of the revision.

The GPU still holds the displaced tiles. The renderer compares the two maps, and
since a shared tile is the same object in both, comparing pointers is enough.
Only the tiles outlined in the figure are loaded.

A step therefore costs a map entry for every tile in the layer, plus the tiles
the stroke changed. The [undo budget](memory.md#undo-history) counts both.

## History on disk

<p align="center"><img src="../assets/engine/saving-history.svg" width="880" alt="A list of tile entries before and after one tile is added. Cut every 64 entries, both groups change. Cut where an entry's CRC-32 is divisible by 8, only the group of 15 entries around the new tile changes."></p>

A generation stores every undo and redo step as a complete state of the drawing.
One entry in a tile list is 92 bytes of JSON, so 257 states of a 950-tile layer
would take 23 MB written out in full. A generation file may not exceed 64 MiB
for all layers together.

States share their parts through three tables:

```text
state   = object numbers, selection number, checkpoint number
object  = record, group numbers
group   = 1 to 64 tile entries
```

Equal objects and equal groups are written once. A stroke adds one version of
its layer and the groups it changed.

The groups come from content-defined chunking. A group ends after an entry whose
own CRC-32 is divisible by 8, or at 64 entries. Cutting at every 64th entry
works until a stroke reaches an empty part of the layer. The new tile then
shifts every entry after it, and all the following groups are new. A boundary
that depends on the entry moves along with it. Groups average 8 entries, and the
group around a given tile averages 15. The figure applies both rules to a layer
of 96 tiles.

Selections have a table of their own. Repeating them in every state produced,
for 256 strokes inside a lasso of 5,500 points, more JSON values than the reader
accepts. The writer applies the reader's limits before it publishes. If the
history doesn't fit, the oldest undo states are left out first and redo is kept
longest. Undo in the running app isn't affected. The size is estimated from
above, so a few states that would have fitted can be left out.

The reader turns states back into steps by computing the difference between
neighbors. It applies each step and compares the result with the state it should
produce, and rejects the history if they differ.

## The `.capy` file

<p align="center"><img src="../assets/engine/saving-package.svg" width="880" alt="The members of a package in file order: mimetype, manifest, tile pack, preview and directory. Opening reads all of them except the tile pack. A manifest record gives the offset, length and CRC-32 of one tile in the pack."></p>

A `.capy` file is a ZIP archive with the drawing and no history. Every save
writes the whole file, unlike a checkpoint, but tiles are copied in their
compressed form and never decoded.

All tiles share one member, stored without ZIP compression. A tile is then a
plain byte range of the file and can be read and checked alone. Equal tiles are
written once: those with the same length and CRC-32 are compared by SHA-256,
then byte by byte.

A ZIP header states a member's length and CRC-32 before its data. Every tile
already has both, so the CRC of the pack follows without another pass over the
data. *P* is the CRC-32 polynomial:

```text
crc(A ‖ B) = crc(A) · x^(8·|B|) mod P  ⊕  crc(B)
```

The writer makes one forward pass and never returns to patch a header. The bytes
are checked against that CRC on their way out, and a mismatch ends the save
before the old file is touched.

Opening starts with the last 22 bytes, which locate the directory. Each member's
own header must agree with its directory entry, and members must follow each
other without gaps, so a file can't show different contents to different
readers. The manifest and preview are read next. The tiles stay in the file
until something needs them.

### Replacing the old file

In a local folder, a save never writes into the existing file:

```text
write a temporary file beside it  →  sync  →  compare the old file
    →  rename over it  →  sync the folder  →  compare the new file
```

A crash before the rename leaves the old file, and one after it leaves the new
file. The first comparison checks the length and SHA-256 of the file on disk
against the version the app last read or wrote there. If another program or
device has changed it, the save goes to a new file beside it, with the device's
name in the file name. The second comparison reads the saved file back and
hashes it. Both read a whole file, so a save reads about twice what it writes.

## Where the code is

| Part | Files |
| --- | --- |
| Checkpoint, load, cleanup | [session_store.rs](../../crates/layer-core/src/package/session_store.rs) |
| Head slots, reclaiming | [head.rs](../../crates/layer-core/src/package/session_store/head.rs), [compaction.rs](../../crates/layer-core/src/package/session_store/compaction.rs) |
| File interface, browser worker | [store_io.rs](../../crates/layer-core/src/package/store_io.rs), [layer-web-store](../../crates/layer-web-store/src/lib.rs), [store-worker.js](../../apps/layer-web-gpu/store-worker.js) |
| When to capture, list of open drawings | [session_stores.rs](../../crates/layer-host/src/session_stores.rs), [recovery.rs](../../crates/layer-ui-owner/src/owner/recovery.rs), [recovery.rs](../../crates/layer-host/src/recovery.rs) |
| Capture of a wet wash | [wet.rs](../../crates/layer-engine/src/wet.rs) |
| Edits, undo, tile maps | [lib.rs](../../crates/layer-core/src/lib.rs), [raster/contents.rs](../../crates/layer-core/src/raster/contents.rs) |
| Loading changed tiles | [raster/staging.rs](../../crates/layer-render-wgpu/src/raster/staging.rs) |
| History states and groups | [session.rs](../../crates/layer-core/src/package/session.rs) |
| `.capy` pack and archive | [resources.rs](../../crates/layer-core/src/package/resources.rs), [archive.rs](../../crates/layer-core/src/package/archive.rs), [codec.rs](../../crates/layer-core/src/package/codec.rs) |
| Replacing a file | [atomic_file.rs](../../crates/layer-core/src/atomic_file.rs), [gallery/folder.rs](../../crates/layer-host/src/gallery/folder.rs) |
