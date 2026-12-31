# Open, import and drop

[Workspace and UI](README.md) · [Color-management journeys](color-management.md) · [PSD and Clip Studio interchange](../reference/psd-and-clip.md)

| User action | Result |
| --- | --- |
| **Open image** | Create a document at the image's oriented pixel dimensions and fit the view. Transparency and the photo's descriptive metadata are kept; the editable `.capy` master is saved separately from the input photo. |
| **Open PSD, PSB, Clip Studio or Procreate file** | Open the layered drawing unsaved (`File ▸ Open…`, canvas or tab drop, Open With or Share). It is written to Drawings on the first edit, Save, or returning to Drawings; closing it untouched writes nothing. In a browser that can't save back to a chosen file, a `.capy` or image opened this way does the same. |
| **Share or Open With pictures from another app** | Where Drawings is available, import them into the top level of Drawings, as Import does. One picture then opens as a drawing; several show in Drawings with the import summary. A `.capy`, `.psd`, `.psb`, `.clip` or `.procreate` file opens as Open does. |
| **Import in Drawings / drop on Drawings** | Import one or several `.capy`, `.psd`, `.psb`, `.clip`, `.procreate` or photo files at once into the top level or open stack under the next free name. Several files import one at a time in the background with progress and Cancel, ending with one grouped summary. |
| **Import image / paste another app's image** | Add a named [Object layer](image-objects.md) per image, with placement handles active. For a `.psd`, `.psb`, `.clip` or `.procreate` file, Place uses its saved composite or preview image, and refuses when none is stored. Place Image centers it on the canvas; external Paste centers it in the view unless the preset specifies otherwise. Pastes of Capy Canvas copies, Paste in Place and Paste Into follow [copy and paste](clipboard.md). The document's metadata does not change. |
| **Drop image on canvas** | The same placement flow, centered at the drop point in document coordinates. |
| **Drop files on the drawing tabs** | Open each `.capy`, `.psd`, `.psb`, `.clip`, `.procreate` or image file as a new drawing tab, as Open does. |
| **Drop onto Layers** | Above, below and into feedback, using the shared group, lock and clipping rules. |
| **Apply placement** | Store each image's position, scale and rotation as its placement; the full-resolution image stays unchanged. |
| **Original Size (100%)** | Restore native pixel scale for the selected images, including after Apply and save/reopen, keeping center, rotation and mirroring. |
| **Import or drop several images** | Prepare every file before inserting, create sibling layers in the provider's order, fit each image and select the batch with shared handles. Apply is one undo step. |
| **Cancel initial placement** | Remove the whole provisional batch and restore the previous selection, with no artwork undo entry. |

Initial fit uses `min(1, canvas_width / source_width, canvas_height / source_height)`,
so small images keep their native size. Embedded print DPI is metadata and does
not change placement.

Applying a placement does not downsample the image to the canvas. A 6000×4000
photo fitted into a 2000×1500 canvas keeps its 6000×4000 samples at about 33%
scale, and Original Size reveals the retained detail. Canvas edges hide
content without deleting it. Display previews may be smaller; a flattened export
samples onto its output grid. The source keeps decoded samples, not the original
compressed bytes.

A batch is atomic: one named Object layer per file, and nothing is inserted if any file
fails or the user cancels. The error names the failed file. A batch that mixes
projects and images is rejected. `ImportIntent::for_drop` decides for every
client: one `.capy`, `.psd`, `.psb`, `.clip` or `.procreate` file opens as a drawing on the
canvas, image-only batches are placed, and several drawings, a mixed batch or a
drawing dropped on a layer row are refused with a shared message. Hosts supply
local files; providers without a local path are rejected. Android opens shared,
viewed, dropped and pasted items only from `content://` provider URIs; it
ignores `file://` URIs, which another app could point at Capy's private storage.

Shared Rust owns destination validation, placement and history; hosts own
external data acquisition and pointer capture. External drags arrive already
recognized and add no hold. Readers are chosen by the file's signature, not its
extension: `.capy` masters (`PK\x03\x04`) open as projects, PSD/PSB (`8BPS`),
Clip Studio (`CSFCHUNK`) and Procreate (a ZIP holding `Document.archive`) files
go through `layer-psd`, brush archives import directly into Brushes
as one set per file, with files that hold one brush sharing a set when several
arrive together (backups offer Merge or Replace), and photos go through the decoders in
[`crates/layer-color/src/photo`](../../crates/layer-color/src/photo). The
[color-management journeys](color-management.md) cover profiles, depth and HDR.

## Layered import behaviour

- **Source files stay untouched.** A `.psd`, `.psb`, `.clip` or `.procreate` file is never
  edited in place. The first Save of an opened import writes a `.capy` drawing
  and shows a notice naming its location, with **Export PSD…** suggesting a new
  file name.
- **Single-file report.** Opening or importing one file opens the drawing. If
  any item was not imported or was converted, the import report opens over it;
  otherwise a notice reports that all layers imported cleanly. Each report row
  expands to layer names (with font names for text); selecting a row selects
  that layer. Hidden layers stay listed and marked hidden.
- **Compare and Use Flattened Image.** When the file carries real saved
  composite or preview pixels (not a placeholder), the report includes a saved
  image row with **Compare** (full-resolution overlay with a return bar) and
  **Use Flattened Image** (one undoable replacement of the layer stack).
- **Layer notes.** Layers with Not imported items show an import mark on their
  thumbnail with accessible label "Import notes". Properties shows a one-line
  summary with **Import Report…** and **Dismiss** (shown in the Layers drawer
  footer where Properties is folded). **Clear Notes** removes the marks while
  keeping the report reachable from the drawing and from its menu in Drawings.
- **Batch summary.** Multi-file imports in Drawings skip system files silently
  and end with one summary grouped into With changes, With all layers, Couldn't
  import (with reasons) and Not drawings or images. Each imported drawing keeps
  its own report, shown once on first open, without Compare.

Format mapping and PSD/PSB export rules live in
[PSD and Clip Studio interchange](../reference/psd-and-clip.md). How the files are read,
including the layers Photoshop puts in a TIFF, is in
[Layered files](../internals/layered-files.md).

An external file launch can arrive before a saved workspace finishes loading.
The shared Open command stays disabled while that workspace is read only. Hosts
keep the file request until the workspace is ready, then submit it on the
session owner; a failed submission must release the queued request so a later
launch can open normally.
