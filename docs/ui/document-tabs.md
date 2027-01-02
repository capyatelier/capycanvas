# Drawing tabs

[Workspace and UI](README.md)

## User experience

A window owns an ordered set of drawings, one selected drawing, and one
canvas. The existing Document Title title-bar component becomes the drawing tab
strip. Tabs divide its available width equally and expand into unused title-bar
space. Each shows its name, unsaved marker, full location in a tooltip, and a
close button. Below 140 logical pixels per tab, replace the strip with a compact
selector showing the current drawing and a scrollable list of all drawings.
Shared Rust packs neighboring items toward the window edges and gives the title
item the remaining interval, including when customization places it in a side
zone. The window controls and 12px window-drag gutters remain available. Customize Title Bar retains its existing geometry
and intercepts inner-tab input. Resizing changes presentation only, never selection or tab order. A selector
remains reachable through the title-bar overflow and keyboard when the title
component is hidden by a customized workspace. With one drawing, show the original
plain title and dimensions at the normal title width, with window dragging;
tab styling, the close button, and the dropdown appear only for multiple drawings.

Tabs are one full-height strip drawn by the `layer-ui-kit` header component,
without an accent underline. Tabs sit one title-bar tile gap apart on the title
bar's translucent canvas surround; the selected tab uses the opaque panel
grey, with full-tab hover/pressed overlays, separators only between adjacent idle tabs, and 24px
circular close controls. Keyboard focus outlines the whole tab; high contrast
adds an inset border. Titles stay centered across the full tab width.
High contrast follows the operating system setting, including changes while a
window is open.

New, Open, desktop/command-line file activation, native drawing drops, and
recovery append and select a tab in the initiating window. External activation
uses the active drawing window, creating one if necessary. File preparation is
serial and belongs to that window; closing it cancels late results. Explicit
New Window remains a way to create a separate window. Place/Paste and image drops
onto a drawing/layer list keep their existing insert-as-layer semantics. Dropping
image files on the drawing tab strip opens them as drawings. Failed or cancelled
opens leave current drawings unchanged. Reopening a path intentionally creates an
independent drawing, consistent with existing opening semantics.

Ctrl+Tab / Ctrl+Shift+Tab cycle drawings, Ctrl+PageDown / Ctrl+PageUp do the same,
Ctrl+W closes the current drawing, and Ctrl+Shift+W or Ctrl+Q closes the window.
The shared, customizable Drawings command defaults to Ctrl+Shift+A and opens the
selector even when Document Title is removed or chrome is hidden in
fullscreen/Zen mode. Text editors retain their keys. Ctrl+N continues to open
the New Drawing dialog. The selector supports keyboard focus,
full names, unsaved indicators, and individual close controls. Tab bodies reorder
after the toolkit's drag slop without a hold for mouse, touch, and pen. Reordering
stays inside the window; no tear-off window is implied. Drop validation, order,
cancellation, and undo/redo of tab order are owned by a small Rust tab model;
layout undo is separate from drawing undo. Compact list rows have explicit grab
handles if reorder is exposed there; otherwise they only select/close.

Closing a tab uses the existing shared Save/Discard/Cancel decision. Discarded
work moves to Recently deleted, with Undo in the notice. Cancelling save, a failed
write or a discard that storage refuses leaves that drawing open. Without any private
storage a discard just closes it. Closing a window while another
stays open visits tabs sequentially, stopping at cancellation/failure; already
approved closes stay closed. Closing the last window asks once about all unsaved
drawings, with Save All and Cancel, and keeps its drawings for the next launch.
Closing the last tab closes the window. Background close selects
the drawing so the user sees what is being saved/discarded, even when its canvas
is unavailable. Select the right neighbor after close, or the left neighbor
when closing the last tab in order. Duplicate names show locations in the selector;
new untitled drawings have stable numbered labels. Workspace ownership is released
only when the final tab/window closes.

### Unsaved mark

The selected drawing's unsaved mark is a dot before its name. When no drawing
name is on screen, the dot sits on the Main Menu instead, whose menu then shows
it on the **Save** icon and not before the name, or on the title bar's ⋯ while
the Main Menu is folded into it. On macOS, whose title bar has no Main Menu, the
window itself is then marked as edited. A title bar with menu labels and no name
shows no dot. `UiSnapshot::unsaved_mark` decides this once from
`document_file.modified` and the items the title bar shows; the title bar, the
phone's ☰ tile and the window title only draw its answer.

## Ownership and switching

The toolkit draws the window frame itself, so the theme background stays visible
while a drawing starts, parks, fails to render or has its renderer replaced; no
other windows show through. The frame's outer corners are rounded at 15px
(`FLOATING_WINDOW_CORNER_RADIUS`) and square when the window is maximized,
fullscreen or tiled. On Wayland, the surface's opaque region excludes the rounded
corners. Compositor effects can apply additional rounding; those effects remain
compositor-owned. No old drawing image or inactive GPU worker is kept for this.

Keep one window and its retained controls. The owner loop holds the active
editor and renderer in their existing slots and every inactive session in a
`DrawingTabStore`. An inactive renderer is stopped; a cleanup worker joins its
render thread and releases its surface, snapshots, thumbnails and pending image
replies. All windows reuse the process GPU device and factory recipes for each
working space and depth.
Reactivation reuses the existing renderer-replacement API, which preserves
editor history, save checkpoints, exact raster roots, camera, selection, tools,
color interpretation, and document-owned proof settings. Recovery ownership is
per tab and switches with its session. Ordinary checkpoints capture every tab,
including parked sessions.
Async writers retain immutable captures from those owners. Activation requests a
checkpoint without awaiting recovery writes, inactive spills or render-thread
cleanup.

Window settings, workspace layout/history/manager ownership, fullscreen, and
window chrome remain window-owned. Copy that window state to the incoming
session through a shared Rust method; do not recreate workspace managers
or replay drawing commands. Document tools/camera/history remain per tab.
Invalidate retained document-dependent UI caches on selection changes.

Switches are serialized and disabled while a document request, modal dialog,
canvas contact, transform/placement, layout gesture, or workspace transition is
in progress. Existing async operations therefore cannot complete against another
document that happens to reuse an epoch/request number. Open requests queue their
prepared result until their initiating request has completed. Pause/cancel proof,
local tone, and histogram jobs and retire them before releasing the old GPU.
Wait for submitted input/restoration and exact raster captures before parking;
ordinary parking never uses the GPU-failure API to discard unsubmitted input.
If activation fails, select the incoming session with the existing unavailable
canvas/Restart Canvas presentation, retaining Save/Discard/Cancel and the ability
to switch away. Do not make successful rendering a prerequisite for closing.

## Memory and disk

Use three storage levels, without serializing the entire session or discarding
undo to make a tab small:

* Active: one GPU renderer per window, existing renderer working-set bounds.
* Inactive RAM: CPU session metadata, history and compressed immutable source/
  raster tiles. Share existing Arc identities between current state and undo.
* Inactive disk: spill compressed TileBlob payloads to a private backing file;
  the same shared tile handles in current state, undo, redo, and recovery now
  reference file offsets. Decode/read only the requested tile, with the existing
  content digest validation. No full-image decompression on activation.

Implement spillable storage behind TileBlob, since both source photos and painted
raster histories already use it. The host creates private temporary storage and
schedules writes on a worker. Write and flush successfully before replacing a
RAM reference. A spill error leaves the original bytes intact. Use immutable spill chunks of at most 8 MiB, reference-counted and removed
after each chunk's last tile disappears, without a free list or compaction. Use
the user cache directory rather than /tmp (which can be tmpfs). Each file is a cache,
not the recovery copy or the user's saved file. Recovery still uses atomic .capy
publication and is never reported as a manual save.

Bound inactive compressed RAM across tabs (64 MiB initial policy), evicting older
inactive payloads first, and serialize spill work. Count unique tile identities
across document and both history directions. Retained non-tile assets, history
metadata, and session overhead are separately admitted against a conservative
window admission watermark (256 MiB initially); recount after edits and reject additional opens with an actionable
error if that unspillable floor is exceeded. Existing documents are never closed
or silently truncated to satisfy admission. Post-edit overage remains usable:
switch/save/close stay available, but further opens are refused. This is an
admission watermark, not a hard bound on all CPU session metadata. Disk-full failures keep drawings in
RAM and block further admission until the user saves/closes drawings or frees
space. Each file read remains governed by existing project/import limits. No
thumbnail for every inactive drawing and no per-tab polling/render timers.

This bounds large inactive pixel payloads independently of tab count. It does
not promise a process RSS ceiling: active renderer/driver memory, allocator
retention, one bounded import, and OS file cache are separate. Tests must measure
owned GPU workers and retained tile bytes, not infer release from widget hiding.

