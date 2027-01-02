# Restoring the editing session

[Technical documentation](../README.md)

Restart restores open drawings without a recovery prompt. Closing the last window
asks once about all unsaved drawings: Save All, or Cancel, which keeps the window
open. It closes only when nothing is unsaved, whatever private storage does. When
the system ends the session, nobody is asked: an open crop, placement or half-drawn
selection ends as with Cancel, and the private copies keep all finished work unless
private storage refuses. The drawings that were open come back either way. Closing a window
while another stays open closes its drawings one by one,
as closing their tabs would; Cancel stops and leaves the window open
(`WindowClose::with_other_windows`). Explicitly closing a drawing still uses
Save/Discard/Cancel and removes it from the next session. Discarded work moves to
Recently deleted with its steps, as does a drawing without a file whose changes are
all undone; the tab stays until that copy is stored. Only where a window has no private
storage at all does Discard close the drawing without a copy. A drawing closed as saved
keeps its undo and redo steps for the next time its file is opened. A successful
manual save changes the saved checkpoint; it does not remove the drawing from the
session.

Drawings restored after an interrupted session have “(recovered)” in their tabs
until a successful manual save, including clean drawings. Orderly restarts
preserve ordinary titles.
A drawing goes on in its own store only when its current checkpoint opens whole,
with every Undo and Redo step and every text and shape layer editable. Any other
drawing stays stored, unchanged and in the session. That start offers it once
with its cause (Retry, Discard Unsaved Work or Later), and the next start tries
it again on its own. When its picture can be read, the question also offers Open
a Copy: a new unsaved drawing with its own store. A drawing whose restore was
still running when the app stopped is not tried again on its own; it is offered
until the painter retries or discards it. Other drawings reopen and continue
checkpointing. Recovery never substitutes an empty drawing for a failed restore,
and a restored drawing replaces the startup drawing only while that drawing is
untouched.

A drawing list that can't be parsed or validated is set aside by the window that
claims it, once: native hosts rename it to `preserved-<id>` beside it and the web
marks its folder `.damaged`. That start shows one "Recovery unavailable" notice
and later starts read past it; its drawings' stores stay on disk. On the web, a
start with no other tab open offers every drawing that no list names and then
removes the damaged list. Missing
membership does not authorize deletion of drawing heads. A temporary read or
permission failure stays retryable in place. Known
per-drawing failures are recorded separately from authored data, so the next
restart can show the original cause. Dismissing a warning changes its visibility,
not its stored drawing or recovery status.

## Capture and completeness

[`SessionCapture`](../../crates/layer-ui/src/session_recovery.rs) freezes the
editor, bounded undo/redo, working selection and editing targets, camera, the
Show guides and Snap to guides switches, manual save checkpoint, name, save
destination and last successful export recipe and destination at one committed
owner boundary. Camera
position is a document point at the viewport center, so a changed window size
does not move the drawing away. Workspace and preference state use their existing
stores. Incomplete gestures, previews, file requests and GPU handles are transient.
A pending manual save can checkpoint committed edits without acknowledging that
save; active gestures and other file operations still block capture.

Checked layer rows, their range-selection anchor and Solo's previous visibility
state live in `WorkingState`. Private checkpoints retain them on both sides of
structural edits and visibility changes, so restart and undo/redo restore the
same checked rows and Solo toggle. Row navigation does not add an undo step.
The image selection and the canvas view origin live there too. The view origin
is the signed integer frame shift accumulated by crops and grows; it replaces a
saved composition origin. History records its change with each canvas edit, so
Undo and Redo after recovery move the camera with the frame's top-left while
artwork coordinates stay unchanged. Renderer rebuilds compare the canvas extent
and source domains as well as the origin, so a right- or bottom-only crop also
rebuilds.

The [`private codec`](../../crates/layer-core/src/package/session.rs) shares the
portable artwork record and resource adapters. It retains typed record identities,
tombstones and checkpoint identities across history. Object versions, raster-tile
and vector-chunk index groups and immutable resource payloads are shared across
historical states.
Sessions written by v1.0.14 omit the vector handle slots and restore an empty
vector store. Their raster `tiles` and `tile_chunks` references load through the
current index fields. Artwork, resources, editing targets and history still pass
the ordinary session validation.
Immutable images are interned by portable ID across all states. Changed-record
transfers carry each value’s image dependency closure, including images retained
only by undo. Conflicting descriptors for one image ID reject the session;
foreign imports remap identities. Portable saves retain authored image uses,
while private history retains deleted uses until their undo owners are released. The
last export's embedded ICC profile uses the same resource inventory and worker
transfer. Session stamps and metadata carry its stable identity; camera-only
checkpoints reuse its payload. Typed metadata keeps those resource owners attached
through preparation, storage and restoration. Private history is not added to
exported `.capy` files. The
worker transfer carries
record changes and resource owners without replaying historical documents on the
input thread. Encoding, validation, decoding, storage and resource preparation run
on workers. `capture_artwork` captures portable artwork; session persistence
requires the distinct `capture_session` type, which includes private history.

The current artwork retains the last submitted frame's evaluation context.
History restores the corresponding authored output context before an artwork
transition, so removing an effect cannot leave a captured phase pointing to it.
Working-only undo and redo retain the captured context and the same artwork
checkpoint. This distinction applies to both archived sessions and worker
transfers without adding an undo step or changing the live editor.

Adding persistent state requires an explicit classification. Capture boundaries
destructure `UiSession`, `CanvasEngine`, `Editor`, `Document`, `WorkingState`, `UiState`, `DocumentFiles`,
`DocumentFileState` and `Camera` without a rest pattern. New fields therefore fail
compilation until they are persisted, reconstructed or deliberately classified as
transient. Edit conversion matches every `Edit` variant; record adapters and
constructors name all fields. Do not weaken these checks with `..`, wildcard match
arms, ignored decode errors or default values for missing private records.

Stored records are strict and bounded. Invalid checkpoint identities, unresolved
references, unsupported records, conflicting immutable resources and invalid
history fail before adoption. Incremental worker decoding validates each restored
artwork graph and editing target before accepting its history entry. The editor's
existing history limits apply to
restored history; a reader does not silently trim history to make it fit. These
checks enforce known invariants; they are not a proof against every possible
hardware or implementation failure.

UI metadata and drawing membership ignore unknown fields under the
[saved-state rules](../ui/settings.md#saving-and-loading). Required identities,
camera values, destinations and history structure still validate before adoption;
this tolerance does not weaken authored package records.

## Private custom programs

Private `capy.effect/2` has two exclusive alternatives: the portable inline
built-in descriptor and all `values`, or `{program,values}` with an embedded
validated custom program. Each application owns its optional consumed spatial
reference; neither alternative creates a definition identity. Built-ins resolve
through the catalog; decoded custom descriptors and their code/table resources
are interned across current artwork, history and worker transfers.

Custom filters are not yet part of the portable format. A writer refuses to save
artwork that uses one, and a reader opens a package containing one as preserved.
The private session and worker formats keep them with the grammar below until a
portable custom filter contract is designed. Custom programs have a stable
`key`, evaluation `contract`, `kind`, `code`, `entry`, keyed `parameters`,
ordered `slots` and literal labels, and execute independently of built-in shader
fusion. Their `slots` fixes the shader layout.
Stored code is authored recovery data. Execution requires an independently
approved program owner. Built-ins resolve through the bundled catalog. Custom
programs resolve through `package::TrustedPrograms`, created from already
approved live program owners. Matching covers the complete authored evaluation
contract, ordered code modules, entry points, passes, parameters and defaults,
constraints, and lookup sample contents. The reader returns the approved program
Arc, retaining its UI fields. Resource identities and declared digests carry no
authority.

Live captures retain approval separately from serialized metadata, including
programs owned only by Undo or Redo. `SessionStore` retains that approval for its
successfully committed current and previous generations. A fresh store has no
custom approval. Unapproved or unsupported authored data stops restoration and
preserves its files; it cannot trigger a copy of an older supported drawing.
A read that runs out of memory goes on to the same picture without its steps.
Only proven damage leads further: to the previous checkpoint, then to the current
picture with its unreadable tiles blank. The refusal counts what each of these
keeps, and `SessionStore::copy` takes that or more, never less. Reading writes
nothing to the store. Embedders can use
`open_with_programs`, `open_parts_with_programs` and transfer
`adopt_with_programs` with independently approved owners. Persisting an installed
custom-filter trust catalog across application restarts remains separate work.

Their parameter dimensions use `scalar`, `count`, `angle`, `time`, or `length` with a
`source_pixels`, `composition_pixels` or `normalized` reference. Built-in dimensions
come from the current catalog; a displayed unit never controls resizing.
Counts require whole bounds and values. A pixel length accepts any value from zero
to 65,536 pixels (or the declared bounds when wider, keeping a negative minimum's
sign), independently of its declared `min`/`max`. Canvas resizing composes the application’s authored spatial mapping without
rewriting its values or reference extent. Values remain finite and within the
accepted data range. Positive periods
used as divisors have a numerical floor of 1/256 pixel; this prevents undefined
zero-period patterns and overflowing integer noise coordinates. The floor affects
evaluation only, and never rewrites the authored value.
The custom evaluation contract `capy.filter/1` fixes shader ABI `5`; artwork has
no separate `abi` field. This contract is independent of built-in parameter
versions. Unknown custom contracts remain preserved.

Custom program parameters are a map keyed by stable keys, with required `kind`,
`default`, `label`, optional `opaque` (default false, color only) and dimensional
declarations. Parameter `kind` is an object tagged by `kind`. Number adds required
finite `min`,`max` and optional semantic `unit` (default empty); `min<=max`.
Count parameters require whole bounds and values. Choice adds required
`options`, a nonempty array of unique stable literal strings or `{value,label}`
objects (at most 256). Other kinds add no kind fields. Values satisfy their kind:
number within bounds, choice one declared option, curves/gradients 2–32 strictly
increasing points/stops in `[0,1]` with endpoints zero and one. Curve ordinates
are within `[0,1]`. LUT resource type and declared working-color binding are
validated together. Custom labels are literal strings. Built-in translation keys
are never saved. Pages, sections, conditional visibility, slider bounds/mapping,
steps and decimal places belong to runtime editor presentation. Custom artwork
opens with plain controls; count controls use whole-number steps.

Custom program `passes` retain `entry` and `sampling` (`neighborhood` with `radius`,
`parameter` with `key`,`scale`,`padding`, or `document`). `lookups` retain code
resource refs, `entry`, ordered parameter `dependencies`, `values`,
`workgroup_size`, `workgroups`. `auxiliary` is `lut3d` with local `resource` and
`color_space` keys, or `analysis` with kind `local_illumination` or `dehaze`.
`constraints` retain kind `ordered_numbers`, `lower`, `upper`,
`gap`. These local strings are not cross-object references. Missing lists are
empty, missing auxiliary is absent. Required scalar fields are not silently
replaced from a newer catalog. Type and dimensional additions are unsupported
until explicitly interpreted by the reader. Runtime `resolution` and
`constant_color` optimization declarations are omitted; reopened custom programs
evaluate at native resolution through their retained code.

## Durable publication and ownership

Sessions are device state: they live in each platform's state folder and are
not backed up ([where the app keeps its files](storage.md)).

Native packed recovery keeps membership and stores under
`sessions/packed/`, outside released layouts' cleanup. Moving a legacy window
holds its window and drawing locks. Flat layouts move stores first, preserving
their keys, then membership and its lock. Both namespace GC gates protect the move;
restart completes partial moves without copying or rewriting released data.
A legacy window whose name is already taken in `packed/`, for example after a
downgrade reused an Apple scene's name, moves under a new name and can be
adopted. A legacy drawing whose key already holds a moved copy is renamed to
`preserved-<id>` where it was. A window or drawing still in use by another
process stays where it is until a later start. An unreadable flat list moves
without its drawings and is set aside as any other unreadable list.

[`SessionManifest`](../../crates/layer-ui/src/session_recovery.rs) owns tab order,
selection, membership and unfinished restore attempts. The native window holds an
exclusive lease; web uses browser locks. A live owner's session cannot be claimed
by another window. Session and artwork identities are distinct from runtime tab
numbers. Window generations and runtime identities stay within the exact integer
range shared with JavaScript; exhausted counters fail instead of rounding or wrapping.

Publish `stage` membership before the first checkpoint of a new drawing. If the
process stops before that checkpoint, the drawing has nothing saved: restore ends
that attempt with `end_unsaved`, which drops the row without a notice and leaves
the window on its startup drawing, and the store's folder stays for cleanup. If
its checkpoint completed, startup can find it. A complete checkpoint cannot
become an invisible orphan between the drawing and window publications.
`reconcile` refuses implicit removal or identity rebinding. Only explicit `remove`
closes a row, and explicit validated `remap` changes runtime identities while
preserving durable keys when restoration races with new work.

The shared [`SessionStore`](../../crates/layer-core/src/package/session_store.rs)
writes packs, generations and head slots.
[Saving and history](saving.md#a-checkpoint-that-can-be-cut-anywhere) explains
their order, how the newest complete state is found and how packs are reclaimed.
Legacy resource files remain readable until a write packs them.

Native pressure storage uses this same writer through `SessionStore::make_durable`.
Tiles retain leased locations after synchronization; live, history and capture
leases protect packs even before a head names them. Checkpoints reuse these
locations, including aliased tile identities. The next checkpoint collects
unreachable unheaded packs. Native range reads use the bounded
`tile_io` queue and its [read cache](memory.md#a-tile-whose-bytes-can-move); Pending reads wake existing
preparation workers, and input ranges remain leased through decode.
Unsupported authored data remains unavailable until its requirements
are satisfied. Membership has no previous-generation fallback, which
would resurrect deliberately closed drawings. Web window lists and the list of
put-away drawings write the same head into both slots, so either slot may be lost.
A store that did not write the current head itself writes it again before it reports
a publication as saved.
Publication errors retain whether rename completed. A close cannot be cancelled
after its membership replacement became visible; a subsequent synchronization
error is reported while the accepted close completes. Republishing identical
membership retries directory synchronization.

Apple retains the expected prior membership across live adoption until the
restore acknowledgement is durable. The next restore or checkpoint finishes
that publication before reading membership again. If editing began during
restoration, incoming drawings append with noncolliding runtime identities;
already live drawings keep their durable keys.

Web uses the same store over one OPFS worker's sync access handles. Required reads
precede writes, each bounded to 8 MiB. The main Wasm instance owns the coordinator
and metadata; the worker verifies range checksums. Released IndexedDB recovery is
read only: import copies resources and heads into OPFS, retaining source identities
and verified generation baselines. A released list or drawing that can't be imported,
because it is missing, damaged or unsupported, is recorded in the import index and
reported once; later loads skip it and the record stays in IndexedDB. If the import
index itself can't be read, import is skipped and a listed drawing without a copy
keeps its row. Independent edits in both stores
remain separate recovered drawings. Original project files remain separate and recovery never
overwrites them.

Cleanup retains current and previous generations plus resources pinned by readers
and accepted work. Resource identity reuse requires matching descriptors and bytes.
Packed resources retain whole packs; collection removes only unreachable packs and
never truncates a pack with reachable ranges. Verified unchanged checkpoints publish
only metadata without opening their payload packs.
Retirement is durable and terminal: a stale job cannot commit to a retired key.
Before removing membership, publish a retirement intent. The intent leaves an
indexed drawing usable, including after a cancelled or failed close. Once the
authoritative manifest excludes its key, cleanup makes retirement terminal, even
if the process stopped between membership removal and resource cleanup. Explicit
discard marks the store as discarded instead, without decoding a damaged
checkpoint; if the mark can't be written, the drawing stays in the session. On the web,
opening the drawing again withdraws the intent, and the released import leaves a
drawing alone that its window doesn't list. The intent
and terminal markers count by presence, whatever they contain, so a close
interrupted while writing its marker still completes. Discarding a directory that
is not a valid store leaves it untouched and still removes the drawing.
Cleanup only removes unindexed stores with that intent, proven retired, with
neither a published head nor a generation, or marked as discarded longer ago than
the Trash keeps files; an unexplained head or generation is preserved. After the window's own folder it goes through the folders that no open
window holds, each under that window's lock. Only a typed file-not-found
error establishes absence. Cleanup never reports an error: it skips a store it
can't claim, read or retire and leaves it for the next sweep. Lock files remain
to avoid replacing a lock inode under another process. After readers release retired resources, cleanup removes
the empty resource and generation directories. A drawing closed without kept steps
keeps only its directory, permanent empty lock file and empty terminal marker. These filesystem
objects accumulate with closed drawings; artwork, history and generation files do
not. Completed tombstones are skipped without lock claims, rewrites or directory
synchronization. The shared store checks reachability across every window manifest and
the list of put-away drawings ([`AwayList`](../../crates/layer-ui/src/session_away.rs),
in `.away/` beside native `packed/` and web `windows/`), and fails closed when any of
them is unreadable. A store that list names is never retired, moved or offered.

Apple performs this sweep after a committed checkpoint, outside the startup
path. The acknowledged drawing remains saved whether or not the sweep finishes.

## Scheduling, restart and close

Hosts coalesce changes on a two-second schedule and skip unchanged session stamps.
Stamps include artwork identity, editor and working-state generations, the save
checkpoint and persisted camera/file state. Clean drawings, selection changes and
camera-only changes are included. A save, a gallery publish or an undo back to the
save is checkpointed at once instead of on that schedule. Unchanged resource
payloads are reused. Each drawing has one accepted checkpoint operation; a completion acknowledges its
captured state, never later edits. Slow storage or a large operation can extend
the unprotected interval beyond the scheduling delay.
Committed cleanup warnings do not acknowledge edits that arrived during the
write. A waiting flush repeats until its current stamp is durable, or reports
failure at its deadline; autosave schedules the remaining edits independently.

Orderly exit waits asynchronously for accepted edits to become durable before
marking a clean exit. That comes last, after the workspace has closed, and a storage
failure doesn't keep the window open. Backgrounding requests
a flush but abrupt termination always depends on the last completed publication.
Browser unload cannot guarantee an asynchronous flush: while a changed drawing's
latest state or latest save is not yet in its recovery copy, the owner reports unsaved
work and the web shell keeps the browser's leave warning. The web store asks the browser to keep
the site's storage once when it opens.

[`SessionRecovery`](../../crates/layer-ui/src/session_recovery.rs) derives every
manifest during restore; hosts publish its snapshots and do the reading,
preparation, adoption and dialogs. A start restores one drawing after another;
opening a file doesn't wait for that, because a ticket stands for one drawing.
`begin` returns a ticket and a manifest with the drawing's restore marker; the host reads only after
that publication replaced the file (`arm`), and ends the ticket on every path. The
marker carries its publication generation, so a late completion cannot end a
later retry of the same drawing. A start that finds unfinished markers
quarantines those drawings. Caught failures are kept in memory only, so they never
block a later start. Failures keep the stored data.

Checkpoints never wait for restore and never remove a drawing that isn't open:
rows leave only through close, Discard or a web origin transfer. A saved drawing
never takes the identity of another open tab. Adoption replaces the startup
drawing only while its original blank stamp still holds; otherwise the restored
drawing opens parked beside it, and admission checks apply before publication.
The recovery dialog shows each drawing's cause, including a diagnostic saved by
the previous start; a stopped GPU's own notice remains reachable while recovery
waits for renderer replacement.

Explicit close prepares fallible owner changes before durable membership removal.
While a close is prepared, the closing drawing refuses edits and ignores late
canvas input, but accepts host reports such as layout measurements and theme
changes, so a window that relays out meanwhile reports no error. After removal, completion must not fail while leaving a live drawing without its
session membership. Resource retirement follows the accepted close; any retained
reader keeps its immutable resources alive until released. Native publication
errors distinguish failure before replacement from failure to synchronize a
successfully replaced index. The latter accepts an already published explicit
close and reports the durability error. New drawing checkpoints still require
fully synchronized membership. Retrying an identical index synchronizes its
directory again before acknowledging it.

A drawing is put away with its steps if its tab is unchanged against its verified
file, nothing is being written for it and it has at least one undo or redo step. Its
checkpoint and `HeadMark::Saved`, the fingerprint of that file, are published as one
generation, then the window list lets go of it. A marked copy is never offered as
lost. Opening a file with the same bytes takes over the copy, preferring one saved
at the same place. The copy supplies `selection`, Solo and the undo and redo steps;
the view, the active layer and mask inspection start as for any opened file. If the
bytes differ or the copy can't be read, the file opens without the steps. Every
other close retires the drawing's store.

`SessionStores` holds each put-away from the moment the tab goes until its copy is
marked. A recovery job handles only the closes that were made before it was queued,
so an older checkpoint can't list a closed drawing again.

Save destinations include an expected fingerprint of the bytes opened or last
successfully saved. Restoration doesn't look at the file: a drawing comes back
saved or unsaved as its copy says. The next Save looks at the file before it
writes. It replaces only bytes it knows, and saves beside a file that another
program changed. If the file is missing or nothing can be created beside it, an
outside file asks where to save. A Gallery drawing whose file is missing is saved
as a new file where that file was, or at the top of its location if the folder has
gone too. If the location can't be reached, the Save fails and the drawing keeps
its file and stays unsaved. Provider permissions remain host-owned; a stored URI alone
does not establish write access. Fingerprints detect changes, but cannot make an
external application's concurrent write atomic with our provider transaction.
Android providers may truncate a destination while copying a completed save.
A manual save therefore makes the private editing checkpoint durable before
opening that destination for writing. A checkpoint failure leaves the original
untouched; interrupted provider writes can restore the private copy. This uses
the same checkpoint writer and keeps the session marked active until orderly exit.

## Regression checks

The [testing guide](../development/testing.md) lists host and device checks.
Private persistence tests exercise every edit family through undo, redo and a
branched history, transferring to a worker, storing, restoring and transferring
back. Storage tests interrupt publication before and after durability boundaries,
kill subprocess writers, corrupt resources and heads, exercise lock contention,
retain live readers during collection and check bounded generations over repeated
edits. `session_stores::recovery_tests::starting_three_times_shows_no_repeating_notice`
starts three times on each kind of damaged recovery record in the flat and
window-folder layouts and requires every start after the first to be silent. UI tests cover manual-save checkpoints, title state, camera, strict records,
membership staging/remapping, stale completion and interrupted restore batches.

Captured-frame context tests retain finite filter phases while removing and
restoring their effects through undo and redo, with a working-only entry first
in each history direction, including renderer contexts supplied after capture.
Both archives and direct worker transfers preserve
the current view, history length and artwork checkpoints across these transitions.

Keep these tests when adding features. A new edit needs meaningful semantic
assertions for both sides of its undo/redo boundary; a shutdown/restart smoke test
alone does not establish that its private representation is complete. Platform
fixtures must also cover new drawing first publication, close cancellation and
failure, dirty and clean restart, and work begun during restoration. Run UI journeys
in both themes and measure painting and navigation while writes are active using
the reference devices in the [performance targets](../PERFORMANCE_TARGETS.md).
