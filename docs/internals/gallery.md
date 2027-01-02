# The gallery

[Editor internals](README.md)

The gallery is a view of ordinary folders. File managers, sync services and
other apps change them too, and the gallery keeps no catalog that could disagree
with them: a list is always read from the folders, up to 8 levels deep and 2,000
folders in each location. This page covers how changes are noticed, what an
incomplete list may be used for, where thumbnails come from, how files are
deleted and moved, and how a tile grows into the canvas.
[Saving](saving.md#replacing-the-old-file) covers how a drawing is written.

## Noticing changes made by others

<p align="center"><img src="../assets/engine/gallery-fingerprint.svg" width="880" alt="Four folders with their entries. Each folder is reduced to a 64-bit hash, and XOR combines the hashes into a stamp. One changed file in /Ink/Old gives that folder a new hash, and the stamp no longer matches the one from the last list."></p>

A file can appear, change or move anywhere in the tree while the gallery is on
screen. The tiles should follow within seconds, and finding out must not open a
single drawing.

A list reads names, sizes and dates and nothing else. Canvas sizes come from the
thumbnail cache. Reading them from the files would open every drawing that isn't
cached, and on a network or cloud folder each of those is a download.

The same metadata gives a 64-bit stamp for the whole gallery. *h* is SipHash
with a fixed key:

```text
e(f)   =  h(name, is folder, date in ms, size, date in ns, can be read)
H(d)   =  h(location, path of d, number of entries, Σ e(f) mod 2⁶⁴)
stamp  =  H(d₁) ⊕ H(d₂) ⊕ …
```

Systems return the entries of a folder in any order, so the entries are added
up. The path in *H* makes a file moved between two folders change both terms.
"Can be read" is false while a cloud service holds only a placeholder. A
finished download therefore changes the stamp although the name, size and date
stay the same.

Each list keeps its stamp. While the gallery is on screen, the app computes it
again every two seconds and after every notification from the system, and lists
again if it differs. The notifications come from inotify, `kqueue` or
`ReadDirectoryChangesW`. On Linux and Apple systems they cover the top folder
and the folders directly inside it, so a change further down waits for the
timer. In the browser, only other tabs of the app send one.

The list and the check share the code that walks the tree. Two separate walks
that hashed slightly different sets of names made a nested folder look changed
at every check, which meant a full list every time. The date of the top folder
is left out. On Windows, a list tests whether that folder is writable by
creating and deleting a hidden file, and that alone changes its date.

A check costs one metadata read for every file in the gallery. On Android the
stamp is a counter instead, raised by the app's own writes and by notices from
the system's media index. A list takes the counter before it starts to read, so
a change that arrives in the middle leads to another list.

### When the changed drawing is open

A drawing can still be open in the app when its file changes. Opening it from
the gallery compares the date and size with the last known ones. If they differ
and the open drawing has no unsaved changes, the file's length and SHA-256 are
compared too, so the same bytes with a new date count as unchanged. Reading
stops one byte after the expected length, which already proves that a longer
file is different.

| File | Open drawing | Result |
| --- | --- | --- |
| Same content | Saved | The open drawing is shown |
| New content | Saved | The file is loaded, and the old undo history is dropped |
| New content | Has unsaved changes | The open drawing is shown, and its next save goes to a new file |

## Lists that aren't complete

<p align="center"><img src="../assets/engine/gallery-answers.svg" width="880" alt="Three answers for a folder of eight files. A complete list may be shown, added to and deleted. A list with a remark may be shown and added to. An unfinished list, with three files missing, may only be shown."></p>

An Android document provider may answer before it knows all the files. A cloud
folder returns the five it has, sets a loading flag and sends the rest later.
Deleting that folder by such a list would move five drawings to the trash and
then remove the folder with three more inside.

Every list therefore carries one of three answers, taken from the flags on the
provider's cursor: complete, final with a remark (`EXTRA_INFO`), or unfinished
(`EXTRA_LOADING` or `EXTRA_ERROR`). The list of a whole tree takes the weakest
answer of any folder in it. On other platforms a list counts as complete. Its
entries can only be taken out by saying which answer is good enough:

```text
so_far()    any answer      showing the folder
settled()   final           adding a drawing, emptying the trash
whole()     complete        deleting, renaming or ungrouping a folder
find(name)  any answer if the name is there,
            complete if it isn't
```

Deleting a folder walks everything below it first and needs a complete answer
from each folder. Only then does the first file move. By the last rule, a
drawing that is missing from an unfinished list doesn't count as deleted.

While a provider is loading, the app keeps the cursor open, since that is how
the provider reports progress. Each notice leads to a new list, until one is
complete. The strict rule has a price: a folder whose provider always adds a
remark can't be deleted or renamed in the app.

## A picture without the artwork

<p align="center"><img src="../assets/engine/gallery-ranges.svg" width="880" alt="Four files drawn as bars with the parts that are read in blue. Of a .capy file these are the manifest, preview and directory. Of a PSD they are the header and the embedded picture, of a JPEG the embedded picture, and of a PNG all of it."></p>

A 12-megapixel photo decodes to 48 MB, and its tile needs at most 512 pixels on
the long side. Many files carry a small picture of their own, and the reader
goes straight to it.

- **`.capy`**: the [directory at the end](saving.md#the-capy-file) leads to a PNG
  preview of up to 512 pixels and to the manifest, which has the canvas size.
  The manifest also records the size and color of its preview. A preview that
  doesn't match is ignored.
- **PSD**: the image resources are walked by their lengths until the embedded
  JPEG. Layers and the flattened image aren't touched.
- **JPEG**: the Exif block can hold a second, small JPEG. The search ends where
  the image data starts, or after 128 KiB.
- **Layered formats of other apps**: the canvas picture that the app stored.

An embedded picture is used at whatever size it has, so a small one looks soft
in a large tile.

A PSD without an embedded picture falls back to its flattened image. A PNG has
to be decoded in full, but its rows pass one at a time through an area average
that holds only the small result, unless the file is interlaced. A JPEG is
decoded at a reduced scale, where the inverse cosine transform already produces
fewer pixels for each block:

```text
scale = 1/f     f = the largest of 8, 4, 2 with  long side / f ≥ 512,  else 1
```

The area average then does the rest. Files over 256 MiB or 16,384 pixels per
side get no thumbnail this way.

### Files that aren't on the device

A sync service can leave a placeholder that shows a name, a size and a date.
Reading it starts a download, so a thumbnail must never touch it. The state is
known without opening the file: from the item's iCloud status on Apple systems,
and on Windows from the attributes that mark a file as recalled on access.
Android has no such mark. There, a folder counts as remote unless its provider
is one of the three that serve the device's own storage.

Tiles for these files use the cache only. For a drawing, a picture of an older
version of the same path is accepted. The download starts when the drawing is
opened.

In the browser, a `.capy` file missing from the cache is read as a whole before
its preview is taken out.

## Keeping thumbnails

<p align="center"><img src="../assets/engine/gallery-fill.svg" width="880" alt="Left: a grid of pictures. Two requested rows are blue, about two and a half rows on each side have textures, and the outer rows are only in the file cache. Right: texture memory against the number of requested pictures. It rises to 96 MiB at 96, 384 and 1,536 pictures, and the texture size halves after each."></p>

Even a small picture costs a file open, a read and a decode, and scrolling shows
empty tiles wherever that hasn't happened yet. Finished thumbnails are kept on
disk, and as textures near the visible part of the grid.

### On disk

The disk cache holds up to 512 MiB, one file per drawing:

```text
name     = FNV-1a-64(location / path) _ date in ms _ size .thumb
content  = "CTH2" or "CTJ1" | canvas width u32 | canvas height u32 | flags u8
           | PNG or JPEG
```

A thumbnail is valid only if path, date and size all match. Writing a new
version removes the older one of the same path. When the app itself renames,
moves or deletes a drawing, it carries the entry over to the new path. A file
renamed by another program is a miss and costs one preview read. A program that
changes a file and keeps both its size and date leaves the old thumbnail in
place.

The entry unused for longest is dropped first. Dropping the oldest write first
would lose a folder cover that is shown every day. The order lives in memory.
For the next start it is stored as the date of each cache file, moved forward at
most once an hour, so reading a thumbnail doesn't normally write to disk.

Drawing previews stay PNG. Opaque pictures from other files are stored as JPEG
at quality 90 with halved color resolution, if that takes less than a third of
the PNG.

### Around the visible part

The grid requests the pictures on screen and those just outside it. They are
loaded first, two at a time. The rest of the folder follows by distance from
them, one picture right, one left, and on outward. These run one at a time and
only when nothing else is loading. They never push anything out of the disk
cache. Once it is full, pictures that aren't in it wait until they are
requested.

Textures are uncompressed and share 96 MiB. The side is halved until *n*
requested pictures fit even if all were square:

```text
side = the largest 512/2^k  with  4 · side² · n  ≤  96 MiB
```

The left part of the figure shows this for 28 square pictures. Each takes 1 MiB,
so 68 neighbors get a texture as well, and the pictures beyond them go only to
disk. When textures have to go, those that were never on screen go first,
starting with the farthest, and then those seen longest ago.

### Drawings with unsaved changes

Such a drawing shows what its tab holds, not its file. The picture is rendered
from the artwork and belongs to one revision of it, so the next change asks for
a new one. Pictures are rendered one at a time, once the requested files are
loaded and the Gallery has finished opening. They never go to the disk cache.
The drawing just left shows the picture of its flight instead.

## Deleting and moving files

Delete moves a drawing into a trash folder, where it stays for 30 days. A JSON
index records when it was deleted and from which folder. The file and the index
can't change in one step, so the order matters:

```text
delete     write the index  →  move the file
restore    move the file    →  write the index
```

After a crash in between, the index has a record without a file, which is
harmless. The other order could leave a file in the trash that nobody knows the
origin of. If the index can't be read, nothing is deleted into that trash and
nothing expires. For a file without a record, the 30 days start when the app
first sees it.

The trash of the main folder is in the app's private data. Inside the main
folder, deleted drawings would still be browsed and synced. Folders that the
artist added keep their own `.recently-deleted`. A move across file systems is a
copy that is published complete, followed by removing the original.

Another program can create a file between choosing a name and using it. Except
on Android and in the browser, moves use a rename that fails if the target
exists. That name then counts as taken and the next one is tried, up to 256
times. Names count as equal if they match in lower case or in upper case, by the
full Unicode mappings: "Straße" and "STRASSE" collide, though their lengths
differ.

A duplicate copies the members of the `.capy` file byte for byte. Only the
manifest gets a new document id, and a signature is left out because it no
longer matches. Transitions follow that id, so two drawings with the same one
would be confused.

A folder can't store the order an artist gives its tiles. That is kept in the
app's own state as a list of names for each folder. Files the list doesn't know
come first, newest first, so drawings that arrive from elsewhere are at the
front. A renamed folder yields a list of old and new paths, and open drawings,
thumbnails and the order all follow it.

## From the tile to the canvas

<p align="center"><img src="../assets/engine/gallery-flight.svg" width="880" alt="Left: the picture at steps of 33 milliseconds, growing from its tile to the canvas and turning on the way. Right: progress against time. Back is pressed after 75 milliseconds; the curve keeps its speed, turns and returns to the tile."></p>

A tap has to show motion on the next frame, before the file has been read. The
interface thread starts the flight at once with the thumbnail it already has and
doesn't wait for the thread that opens the drawing.

One number *p* runs from 0 at the tile to 1 at the canvas, on the toolkit's
[critically damped spring](../ui/toolkit.md#motion-without-layout) with
ω = 18 s⁻¹. Position, size, angle and corner radius are all interpolated by *p*.
Back during the flight changes the target to 0 and keeps the current *p* and its
velocity, as in the right part of the figure. A drawing that can't be opened
returns to its tile the same way.

The ends of the flight can move as well. In date order, saving a drawing on the
way out moves its tile to the front, and a turned window moves the canvas. The
new path doesn't start at the picture, so the shown position *S* is blended into
it over 160 ms:

```text
shown(t) = lerp(S, path(p(t)), 1 − (1 − t/160)³)
```

Frames can be late while a drawing loads. Each frame advances the flight by at
most 33 ms, so a stall pauses the picture where it was and doesn't make it jump
ahead. The thumbnail stays until the canvas shows the whole view. It then fades
out as (1 − *q*)³(1 + 3*q*), with *q* on the same spring.

On the way back, the picture that shrinks is rendered from the artwork, with at
most 1,024 pixels on the long side. A copy of the window would be sharper on a
large screen, but the panels are drawn into that window and would shrink along
with it. The canvas stays in place until the picture is ready.

## Where the code is

| Part | Files |
| --- | --- |
| Lists, stamp, trash, moves | [folder.rs](../../crates/layer-host/src/gallery/folder.rs) |
| Complete and unfinished lists | [listing.rs](../../crates/layer-host/src/gallery/listing.rs), [CtkGalleryStorage.kt](../../apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkGalleryStorage.kt) |
| Storage per platform | [native.rs](../../crates/layer-host/src/gallery/native.rs), [android.rs](../../crates/layer-host/src/gallery/android.rs), [opfs.rs](../../crates/layer-host/src/gallery/opfs.rs) |
| System notifications, cloud status | [Linux](../../crates/layer-linux-common/src/gallery_watch.rs), [Windows](../../crates/layer-windows-common/src/gallery_watch.rs), [Apple](../../crates/ctk-apple/src/gallery_fs.rs) |
| Previews and embedded pictures | [codec.rs](../../crates/layer-core/src/package/codec.rs), [photo_reader.rs](../../crates/layer-host/src/photo_reader.rs), [sink.rs](../../crates/layer-color/src/photo/sink.rs) |
| Disk cache | [thumb_cache.rs](../../crates/layer-host/src/gallery/thumb_cache.rs) |
| Checks, fill order, textures, opening | [owner/gallery.rs](../../crates/layer-ui-owner/src/owner/gallery.rs) |
| Order, names, conflicts | [layer-ui/src/gallery](../../crates/layer-ui/src/gallery/mod.rs) |
| Flight | [shared_element.rs](../../crates/ctk/src/overlay/shared_element.rs) |
