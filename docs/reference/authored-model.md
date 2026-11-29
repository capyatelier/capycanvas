# Authored artwork, working state and capture

[Technical documentation](../README.md)

The shared editor and codec use the typed authored model in
[`authored/artwork.rs`](../../crates/layer-core/src/authored/artwork.rs).
[`Document`](../../crates/layer-core/src/lib.rs) owns that artwork and separate
working state. Renderers consume typed scene views and immutable snapshots.
[Package grammar](capy-package.md) owns wire spelling, integrity, preservation and
transport rules; this guide owns runtime state and resource lifetime.

## Objects and identity

An artwork owns typed stores for compositions, stacks, occurrences, paint
sources, image objects, coverage sources, effects, saved
selections, guides and outputs. Every authored record has an opaque 128-bit
portable ID. A decoded ID maps once to a typed `u32` handle. Each store allocates
handles monotonically and never reuses a slot during its lifetime; exhaustion
fails admission before mutation. An occurrence handle cannot stand in for a
paint-source or coverage-source handle. Handles are meaningful only with their
store owner. Independent opened drawings with equal portable IDs remain distinct
runtime owners.

A store slot is stable across deletion and undo. Deletion removes the live value;
the inverse edit owns the removed record and its immutable roots and can restore
that same slot. A missing slot is an error, never an implicit empty source. Store
slots, indexes, allocator cursors, revisions and process addresses are not portable
identity. Reopening resolves portable references into a fresh set of handles.

Deletion, merge and effect replacement use `Document::effect_edits` to remove
saved output phases alongside the application. Each application retains its
immutable program directly. Undo retains the application ID, values, spatial
reference and program owners; equal programs share storage without an authored
definition identity.

Stacks own front-to-back layer order.
An occurrence has at most one containing stack. Groups refer to nested stacks;
there is no second authoritative parent
field or flat layer order. Parent, sibling, clipping, ancestry and target indexes
are derived at structural publication. Ordinary painting resolves its destination
once and uses compact source handles without portable-ID or linear parent lookup
per dab.

A paint source owns editable local pixels. An occurrence owns one use of content.
Two sources can share immutable tiles or an imported image without sharing edits.
Independent Duplicate allocates new source and occurrence IDs and initially shares
immutable resources. Resource deduplication never aliases editable source identity.
A future linked duplicate has multiple occurrences referring to one source; the
baseline preserves that shape without enabling edits to it.

The `authored::GraphShape` projection validates relationship types, cardinalities
and dependency bounds. Its `Editable` result qualifies only topology; editable
adoption also requires payload, wire-schema, integrity and device admission.
The projection owns no pixel data and is built at structural boundaries, never
per frame. `authored::Store` supplies the stable typed slots.

## Records and working state

[`Artwork`](../../crates/layer-core/src/authored/artwork.rs) holds the typed
stores, root composition, default output, photo metadata and retained ancillary
extensions. [`Store<T>`](../../crates/layer-core/src/authored/store.rs) shares its
slot inventory and immutable record owners; a changed record replaces only that
owner. Its portable ID belongs to the slot rather than a field inside the record.
Snapshots share unchanged stores and records.

The tables list runtime fields and their contracts. The package grammar specifies
which values may be omitted on wire. Required values cannot acquire defaults from
current UI preferences.

### Document and working state

| Field | Owner and default | Required assertion |
| --- | --- | --- |
| `Document.artwork` | Typed authored stores and identities. | Save/reopen preserves every retained authored record, including hidden and unplaced content. |
| `Document.owner` | Fresh runtime document owner. | Equal portable IDs from independent opens cannot admit each other's asynchronous results. |
| `Document.revision` | Monotonic runtime mutation generation. | Omit on wire; use owner and relevant generations when accepting asynchronous work. |
| `Document.scene_index` | Shared derived order, parent and source-use indexes. | Rebuild at structural publication; source-only painting and parameter edits keep the same topology index. |
| `Document.next_stroke_id` | Transient contact allocator. | Omit on wire; exhaustion fails before mutation. |
| `WorkingState.occurrence`, `target` | Optional selected occurrence and explicit `SourceTarget`; a new drawing chooses its first paint occurrence. | Delete/undo repairs or restores both atomically; portable save omits them. |
| `WorkingState.selection` | Optional current selection in composition coordinates. | Portable save omits it; selection undo, painting restrictions and parked tabs retain it. |
| `WorkingState.selection_overlays.visibility` | Transient per-occurrence visibility for saved-selection overlays; absent entries are visible. | Navigation and eye toggles never edit artwork; delete repairs entries, undo restores them, and private recovery retains them while portable save omits them. |
| `WorkingState.selection_overlays.properties` | Transient per-saved-selection overlay color and opacity; absent entries use sRGB red `[1,0,0,1]` and `0.5`. | Property edits preserve artwork and redo; parked tabs and recovery retain them, while portable save omits them. |
| `WorkingState.inspect_mask` | Optional occurrence whose mask is inspected. | Omit from portable artwork and output pixels. |
| `WorkingState.view_origin` | Accumulated signed integer offset of the canvas frame from crops and grows, initially `[0,0]`. | Working edits, history and private sessions record it; Undo/Redo and camera follow use its change without editing artwork coordinates; portable save omits it. |
| `WorkingState.generation` | Runtime working-state generation. | Reject stale working requests without treating navigation as an authored edit. |

`DocumentNames` supplies localized initial names. Created occurrence names are
literal authored strings, not live localization keys. A new drawing has a white
[Paper](../development/paper.md) fill at the bottom, which takes no mask and
stays below the other root layers. Window titles, locations,
permissions, tab order, camera, tool settings and view toggles remain with their
shared session or workspace owners.

### Composition, stacks and output

| Field | Meaning, default and units | Required assertion |
| --- | --- | --- |
| `Artwork.id` | Drawing portable identity; new unique ID. | Preserve for the drawing lifetime; opening the same ID twice does not share mutable stores. |
| `Artwork.root`, `default_output` | Typed composition and output handles. | Resolve portable references once on decode; handles never become portable identities. |
| `Composition.size` | Positive integer frame extent in composition pixels. | Crop/grow changes the frame and shifts root offsets, never discarding out-of-frame content. |
| `Composition.color` | Working RGB primaries and committed sample depth; default sRGB/U8. | Preserve U8/U16/F16/F32 codes and independent imported interpretation. |
| `Composition.blend` | Blend domain, initially Linear. | Perceptual and Linear retain their evaluation rules and admission restrictions. |
| `Composition.resolution` | Optional exact positive rational physical density on both axes, with inch, centimetre or metre units. | Round-trip rational pairs and units without normalization; changing resolution alone does not invalidate pixels. |
| `Composition.result`, `Stack.entries` | Typed result stack and front-to-back occurrence order. | Preserve membership, including empty stacks; no parallel flat order or authored parent field. |
| `Output.composition`, `name` | Output source composition and literal UTF-8 name. | Preserve output identity independently of presentation name. |
| `Output.context` | Effective effect phases; the runtime elapsed origin is not saved and reopens at zero. | Evaluate captured source roots at these phases, never reconstruct phases from elapsed time and the latest rate. |
| `Output.proof` | Optional proof intent with immutable profile resource. | Preserve name, profile, intent, black-point compensation, paper and black-ink simulation; temporary proof toggles are omitted. |
| `Output.sdr` | Exposure, contrast, headroom, highlight-color fraction and balance; defaults `0`, `1`, `2.3004484`, `0.3`, `0`. | All five values survive save/reopen; screen capability never changes authored intent. |
| `Artwork.metadata` | Exact opaque Exif, XMP and IPTC blocks, initially absent. | Preserve metadata unrelated to output; placing another image does not replace drawing metadata. |
| `Artwork.extensions` | Retained ancillary records and immutable resource ranges. | Apply copy-safety and reference-closure rules without losing original encoded bytes. |
| `Guides.rulers` | Stable portable ruler IDs and Straight, Parallel or Radial geometry in composition pixels, initially empty. | Round-trip and undo preserve geometry and identity; stroke constraints remain transient snapshots. |

### Occurrences and paint sources

| Field | Meaning, default and units | Required assertion |
| --- | --- | --- |
| `Occurrence.content` | Paint-source use, image-object use, nested stack, effect application or saved selection. | Groups, effects and selections do not acquire fake paint sources. |
| `Occurrence.name` | Literal UTF-8 name supplied at creation. | Rename preserves identity and does not invalidate pixels. |
| `Occurrence.visible` | Artwork contribution visibility, initially true; fixed true for saved selections. | Hiding artwork contribution does not disable a source demanded by an explicit input. Selection overlay visibility belongs to working state. |
| `Occurrence.opacity` | Finite contribution factor `[0,1]`, initially 1. | Affect only this occurrence and retain pass-through interpolation. |
| `Occurrence.blend` | Actual blend operation, initially Normal. | Pass Through is an explicit mode; isolating a Pass Through group makes it Normal. |
| `Occurrence.attachment` | `None`, `Clip` or `Effect`, initially None. | Publication resolves a common clipping base or an effect owner from sibling order, independent of visibility. |
| `Occurrence.offset` | Signed integer offset in the containing stack's pixels for paint, object-layer and group content, initially `[0,0]`. Effects and saved selections have no offset. | Ancestor offsets accumulate with checked arithmetic; moving a group moves its descendants once. Editor admission bounds each value; image objects own their affine geometry. |
| `Occurrence.locked`, `alpha_locked` | Editing locks, initially false. | Derive ancestor locks; valid undo restores records without changing source sample identity. |
| `Occurrence.reference` | Authored reference designation, initially false. | Preserve independently of visibility and rebuild reference scopes after grouping or reorder. |
| `Occurrence.mask` | Optional `MaskUse` in the occurrence's mask slot. | Source edits differ from use enablement, linkage, inversion and offset edits. |
| `PaintSource.domain` | Explicit local pixel domain. | Canvas shrink does not shrink the source; domains and occurrence offsets remain independent. |
| `PaintSource.raster` | Immutable sparse revision, initially empty, with color and material planes. | Preserve tile codes and unchanged compressed bytes; missing overrides reveal the imported base. |
| `PaintSource.base` | Optional immutable image binding, absent for new paint. | Retain the shared image ID, nonnegative integer paint-local offset and `SourceProfile` or `WorkingPixels` policy. The entire image rectangle must fit the paint domain. Shared color-job capture omits source-profile paint bindings; adoption restores them by paint ID and interns matching image, raster tile and proof profile owners before validation. Source job preview and adoption use the same strict resource pool for returned immutable samples. |
| `PaintSource.color_mode` | Full color (default), Grayscale, or Two-tone. | Store full color as RGB + alpha and reduced modes as gray + alpha at the document precision. Changes convert existing pixels in one undo step; subsequent edits obey the selected mode. |
| `PaintSource.operations` | Accepted transient raster commands and immutable inputs. | Package preparation refuses unfinished commands; represented pending revision promises may be retained. |

Composition frame, source domain and occurrence offset are independent. Source
domains are explicit and do not fall back to canvas size. Whole-tile rebasing
changes local coordinates, the base offset and the occurrence offset in one
transaction without losing hidden tiles. A whole-pixel layer move changes only
the offset. Exact flips and quarter turns permute samples into new immutable
images; other layer transforms resample the current content once and publish the
new source roots with their offset in one undo step.

### Coverage, mask use and saved selections

| Field | Meaning, default and units | Required assertion |
| --- | --- | --- |
| `CoverageSource.domain` | Explicit local pixel domain. | Preserve coverage outside the composition frame. |
| `CoverageSource.raster` | Sparse immutable scalar revision, initially empty. A mask made from a selection stores the selection's coverage here. | Missing tiles retain the declared default coverage; coverage is not image alpha or luminance. |
| `CoverageSource.default_coverage` | Finite scalar `[0,1]`, initially 1 for Reveal All. | Freeze missing-tile and out-of-bounds coverage independently of use inversion. |
| `CoverageSource.operations` | Accepted transient coverage commands and retained inputs. | Omit commands from portable data; retain the committed scalar revision promise. Operation coverage for erase, clear, selection-to-layer and transform jobs travels in `CoverageSnapshot.selection`, never in the coverage record. |
| `MaskUse.source` | Typed coverage handle; use identity is occurrence plus mask slot. | Unlink/relink preserves coverage-source identity. |
| `MaskUse.enabled`, `linked` | Application and owner linkage, initially true. | Disable preserves source data; toggling linkage preserves displayed coverage. |
| `MaskUse.offset` | Signed integer offset `M`, initially `[0,0]`. The mask's document origin is parent offset plus owner offset plus `M` when linked, parent offset plus `M` when unlinked. | Unlinking stores owner offset plus `M`, relinking subtracts it, so coverage stays in place. A linked mask follows its owner; moving an image inside its layer never moves the layer mask. |
| `MaskUse.inverted` | Use inversion, initially false. | Apply after stored and default coverage. |
| `SavedSelection.selection` | Authored `Selection` geometry or immutable pixel coverage. | Preserve independently of current working selection; do not composite exported color. |

Saved selections retain `Selection.shape`, `affine` and `inverted`. Contours use
finite pixel coordinates and the even/odd rule. Pixel selections retain origin,
extent, sample representation and immutable coverage. An absent current selection
and an empty current selection remain different working states. Saved-selection
painting changes its authored coverage; loading it into current selection changes
working state and remains undoable without marking artwork dirty.
Selection occurrences retain names, order and edit locks; their geometry lives in
the selection, not an occurrence offset. Their
artwork-only flags are fixed: visible, unit opacity, normal blend and isolated
blend, no reference designation, alpha lock, mask or attachment. Overlay display
changes do not alter saved coverage or portable records.

### Source and material resources

An `Image` is an immutable portable-ID-bearing owner around the existing shared
`Resource<SourceImage>` mechanism. Paint bases and image objects retain it directly;
there is no editable image store, image handle or image undo edit. Replacement
paint/object records retain previous images for undo. Image equality includes its
portable identity. One image ID must retain the same descriptor and immutable
profile/tile payloads across current records, Undo, Redo and operation captures.
Admission compares shared owners or verified encoded tile fingerprints without
decoding samples. Foreign imports reject IDs shared across image, tile and profile
kinds before assigning fresh IDs to the immutable dependency closure while
preserving shared backing.

Images retain `extent`, `resolution`,
`interpretation.{channels,depth,profile,profile_assumed}` and complete tiled samples.
Gray, GrayAlpha, RGB, RGBA and CMYK images preserve their own color interpretation.
The paint binding controls document-color edits: `SourceProfile` preserves that
interpretation; `WorkingPixels` requires explicit working RGBA, matching document
depth and built-in profile, with `profile_assumed` false. A working-color change
replaces the selected paint binding's image without changing other image users.
ICC bytes and tiles remain immutable resources. Physical resolution retains exact
rational units.

Base offsets may cross tile boundaries. The renderer gathers each paint-local
256-square window from at most four decoded image tiles and clears the area
outside the finite image rectangle to transparent. Painted override tiles replace
the base, including authored transparent samples. Unedited Gray/RGB bases have
known content bounds at their paint-local offset; pending operations require
evaluated bounds even while their raster backing remains empty.

### Object layers and image objects

An Object layer occurrence refers directly to one `ImageObject`. The occurrence
owns its name, visibility, opacity, blend, mask and effects. There is no collection
record or second layer hierarchy. Object layers are isolated, can serve as
clipping bases and can own attached effects.

An `ImageObject` retains an immutable `Image`, one `Affine64` placement and
`Nearest` or `Linear` interpolation. Linear is the insertion default. The six
finite F64 coefficients map source coordinates into the layer frame as
`[xx,yx,xy,yy,tx,ty]`; validation requires an invertible map and finite image
bounds. Nonfinite and singular mappings are invalid; finite mappings beyond
implemented numerical support are unsupported. Duplication allocates new
occurrence and object IDs while sharing immutable images. Foreign layer import
assigns fresh image, tile and profile IDs across the dependency batch while
preserving shared payloads. Object-only documents need no paint source.

A vector layer is an Object layer whose occurrence refers to one `VectorObject`
([`vector.rs`](../../crates/layer-core/src/authored/vector.rs)). It holds the
layer's item records in immutable chunks of at most 64, each a resource that
history, saves and duplicates share. Paths keep their geometry and style behind
`Arc`, and a path longer than 256 anchors keeps them in runs of 256, so an edit
copies only the chunk, path and run it changes. Item IDs are nonzero `u64` values
local to the layer, kept through edits. The object keeps a next item counter above
every ID it holds, including IDs inside unknown data; `allocate_ids` hands out IDs
from it in sequence, deleting never lowers it, and undo restores the earlier
counter with the earlier object. Anchor points, handle offsets and stroke widths
sit on the 1/256-pixel grid: anchor and style constructors and transforms snap
them, so a file holds exactly what memory holds. The object
also keeps its `Slot` list, images and opaque resources that records written by
a newer version name by index; edits keep it, and paths copied or merged into
another object drop the unknown data that names items, nested records or, unless
both objects share their slots, those slots. Each
chunk keeps its sorted item IDs and container nesting, and an object remembers
that it validated, so a vector edit that replaces an existing object checks only
its new chunks and the identities they introduce, and skips resource-closure
admission. Picking and marquee selection go through a `VectorIndex`, a grid of
256-pixel cells over visible, unlocked paths that follows a new object version by
reindexing only the chunks it replaced. The working state's `vector_items` names selected paths of one
vector layer; edits drop paths that no longer exist, and sessions do not save
it. The wire form is in [vector records](capy-package.md#vector-records).

Shared `Document` planners create one layer per imported source and replace
placements through atomic reversible record edits. Ordinary layer planners own
delete, duplicate, reorder, visibility and rename. Layer selection determines
selected objects; there is no separate object-selection field. Picking, bounds,
affines and interpolation live in
[`object_edits.rs`](../../crates/layer-core/src/authored/object_edits.rs).
The session preflights candidate affines before publishing history. A rejected
sampling request preserves the document and both history directions. See
[Object layers](../ui/image-objects.md) for user-facing behavior.

`RasterData.tiles` retains plane, local tile coordinate, pixel descriptor and
immutable publication. Color, Wetness and WatercolorWetness are paint-source
planes; Mask is scalar coverage-source data. `RasterData.watercolor` retains
`wet_edge`, `burnt_edge` and `edge_width` as live committed material state. Its
first two values are fractions `[0,1]`, and edge width is local pixels `[1,16]`.
Absent material state stays absent. Per-contact reservoirs and coverage are
transient. Save/reopen must preserve both the present appearance and the next
stroke's wet behavior.

A resource identity comprises immutable owner and block identity. Loaded tile
cache keys use that identity; generated tiles may use their pixel descriptor and
compressed fingerprint prepared on the compression worker. Both include sample
interpretation and require no decoded hashing on opening or input. A portable
resource ID, byte offset, checksum or `Arc` address alone does not establish
identity across independent opens. Unchanged resources keep their runtime identity
across captures, independent of archive layout. Integrity checks and optional
strong deduplication remain separate from editable source identity.

### Effects

| Field | Authoritative owner and defaults | Required assertion |
| --- | --- | --- |
| `EffectApplication.program` | Shared immutable runtime program. | Built-ins resolve catalog programs; private custom programs retain code and literal metadata without definition IDs. |
| `EffectApplication.values` | Values in validated compact ABI slots, addressed externally by stable parameter keys. | Wire decode maps keys once; control rename/reorder never retargets values. |
| `EffectApplication.spatial` | Optional F64 reference-to-composition affine mapping and positive reference extent. | Required for coordinate-dependent built-ins and private custom programs; absent for built-in pointwise programs. Crop translates once, image orientation and size compose the mapping and preserve extent and parameter values. |
| `EffectParameter.dimension` | Catalog-owned dimension for built-ins; embedded schema for custom filters. | Pixel lengths use the authored reference coordinates; image resize composes its scale into the mapping. Count bounds and values are whole numbers. |
| `EffectParameter.opaque` | Color-control capability, default false. | RGB-only controls author opaque colors; stored alpha remains intact even when the filter ignores it. |

Built-in pointwise programs omit the spatial reference. Private custom programs
retain it because their shader contract can consume reference coordinates.

Built-in shader ABI, code, passes, preparation, labels, page layout and slider
presentation are runtime details. They are absent from artwork records. Rendering
may change slightly with bug fixes; authored values must remain readable and
editable. No shader generations or retained historical built-in implementations
are required.

Portable saves refuse custom programs; recovery and worker captures keep them.
Custom programs retain code, ordered slots, kind, alpha/space policy,
passes, time input, lookup declarations, auxiliary bindings, literal labels,
parameters and constraints. They execute separately from built-in fusion. Their
schema includes accepted numeric bounds, units and dimensions. The fixed
`capy.filter/1` evaluation contract uses shader ABI 5 without a separate artwork
ABI field. Editor pages, sections, visibility conditions, slider bounds/mapping,
steps and decimal places are omitted, along with runtime resolution and constant
color optimizations. Reopened custom programs use plain controls and native
evaluation. Runtime filter packages can still declare these presentation and
optimization details.

Every application saves every value under its stable key, including defaults.
Choice selections use stable option IDs; runtime indices are derived on load.
Built-in choices and LUT color-space IDs map explicitly to GPU codes. Numbers, toggles,
portable colors, curve control points, gradient stops and LUT bindings remain
authored data. Missing values and unknown parameters/options never silently use
current defaults. Fixed-file fixtures protect the supported authored meaning.
Readers convert data versions written by 1.0.15 and later releases; formats from
before 1.0.15 and formats that never shipped have no conversions.
See the [package contract](capy-package.md) for the wire grammar and evolution rules.

## Validation and supported editing

Validation distinguishes malformed data, valid unsupported content and device
admission failure. Validate every retained object, including disconnected and
unplaced content, before choosing editable mode. Visibility and output reachability
do not hide unsupported semantics.

`Document::validate_integrity` checks retained payloads and resource representations;
`Document::admit` checks execution limits, and `validate` combines both. Native
`ImportedDocument` candidates retain their original backing, output inventory and
verified preview through color and renderer preparation. Unsupported execution
returns Preserved; invalid required data returns Recovered view or Failure.
Cancellation remains cancellation and cannot publish either an editor or a view.

Native construction and resource-changing edits check the complete immutable
resource closure, including accepted command inputs and undo/redo roots. A resource
ID in the live closure identifies one kind, descriptor and backing owner; it
cannot overlap an authored record ID. Verified worker adoption interns equivalent
resources before admission.
Affine-only object edits retain their owners and skip resource-closure admission.
Occurrence and mask offsets, and their accumulated sums, beyond the editor's
integer admission preserve the package instead of rounding.

1. Check unique IDs, reference existence, relation types, finite numbers, domains,
   resource descriptors and required parameter/port keys. Resource references do
   not become evaluation edges. Malformed references remain invalid even inside
   otherwise unsupported records whose visible reference structure is known.
2. Reject instantaneous evaluation and stack containment cycles. Bound object/edge
   counts and nesting;
   do not apply the evaluation DAG rule to arbitrary ancillary/resource links.
3. The editable subset has one composition, one root stack and one canvas output.
   Every occurrence has at most one containing stack, every nested stack at most
   one group owner, every effect application at most one occurrence, and every
   editable paint/coverage/selection source at most one use. Immutable programs
   and binary resources may have any admitted number of uses.
4. Count uses through reused stacks as well as direct source references. Two group
   occurrences using one nested stack are unsupported even when its paint source
   has only one direct occurrence reference. The same rule applies when one or
   both group uses are retained unplaced.
5. Empty stacks and intentionally unplaced objects are valid. Do not garbage
   collect authored records merely because the current output cannot reach them.
   Unknown non-ancillary content anywhere selects preservation mode. Unknown
   ancillary records follow the package's explicit ancillary/copy-safety rules.
6. Apply editor restrictions only after structural validation. Multiple outputs,
   composition contexts, explicit shared mattes and reusable interfaces can be
   structurally valid but unsupported for editing. Never flatten them to an
   editable subset or silently drop the unsupported records.

Source `color`, scalar `coverage`, and stack operations are different port types.
A typed endpoint includes object identity and stable port key. Color ports define
bounds, coordinates, sampling, working/profile interpretation and alpha association;
coverage ports define scalar range, domain and missing/out-of-bounds behavior.
Absent ports use a frozen type-defined default or fail validation. Unknown ports
select unsupported content. No implicit alpha-to-coverage or luma conversion is
introduced by the container.

The existing common stack evaluator owns baseline ordering. Evaluate entries
bottom-to-top. Isolated groups start transparent; pass-through groups interpolate
`B + opacity * mask * (group(B) - B)` in the applicable blend domain. Pass-through
groups cannot clip, own attached effects or serve as clipping bases. An explicit
isolate-and-attach edit changes mode and relationship atomically.

Consecutive clipped content uses the first eligible unclipped paint layer, image
layer or isolated group below it as a common base. Attached adjustment rows and saved selections
do not become bases. An owner's content and mask feed its attached effects
bottom-to-top before outer clipping; effects may expand alpha. Hidden effects
are bypassed, and hidden owners suppress their chain without retargeting it.
Attached effects and their owner occupy consecutive stack entries. Saved
selections stay outside this unit: insertion inside a chain moves above its top
effect, and attaching across selections moves those selections above the chain
in the same edit. A position below the owner remains valid.
An unattached adjustment transforms its scoped lower composite and cannot split
a clipping run. Generators remain content and cannot become direct targets.
Masks retain source evaluation, offset, inversion and application as separate
stages.

## Shared edits, targets and undo

The ordered shared editor owns authored stores and working state. Working state
contains current selection, selected occurrence, explicit drawing target, image
selection, mask inspection, canvas view origin, saved-selection overlay
visibility/color/opacity and its own mutation generation. Existing UI/session owners retain
camera, tools, tabs and preferences. One transaction can update artwork and working
state atomically. Working-only changes do not advance the artwork saved checkpoint;
selection undo remains in shared history.

`SourceTarget` selects a typed paint, coverage or saved-selection destination.
`WorkingState.occurrence` supplies the occurrence context separately. Stroke
admission resolves group locks, mask linkage, coordinates and source generation
once. The source handle selects mutable backing;
the occurrence context selects offset and editing policy. A query for an
occurrence is not a query for its raw source. Deleted or changed targets are
revalidated at a contact boundary, never silently rerouted mid-stroke.

[`Edit`](../../crates/layer-core/src/lib.rs) has one `RecordChange<T>` variant per
authored store, `Working`, `SetRaster` and an atomic `Batch`. A record change binds
a typed handle to its portable ID and an optional replacement; absence removes
the live value. `Document.apply` validates the final candidate and returns its
inverse. Structural batches rebuild topology only after every record change;
raster and parameter changes validate payloads without rebuilding topology.
`Edit.changes_image(&Document)` distinguishes pixel changes from names, locks,
reference designation and physical resolution.

Inverse edits retain typed records, source roots, parameters and affected working
state.
Deletion explicitly chooses whether to remove exclusive content with its use;
shared or intentionally unplaced content cannot disappear as a side effect.
Duplicate/paste remaps selected authored identities and visible bindings, while
sharing immutable resources. Unsupported preservation records are not an implicit
license to clone content whose copy contract is unknown.

Undo/redo restores the same handles and immutable roots, with admission in both
directions. It does not reconstruct a picture or allocate replacement identities.
[`RootInventory`](../../crates/layer-core/src/lib.rs) traverses immutable rasters,
images, selections, LUTs, meshes, profiles, programs and ancillary package
backing, including retained command inputs. Ancillary descriptors and resident
package owners are counted once across shared resources and retained inventories.
The package byte source reports resident ownership without reading ranges; file
backing without a memory cache reports zero resident payload bytes. Current ownership accounting deduplicates shared backing held by
live stores and snapshots. History admission reserves both forward and inverse
ownership after pending producers release temporary inputs; a bake retaining old
inputs cannot hide the eventual cost of undo. Removing the last rendered use does
not release a source still held by a bake, contact-start read, history or save.

`RasterRevision` and `RasterTile` remain immutable single-publication promises.
Capture can retain pending promises; workers await them off UI/input/render
submission paths. Errors remain visible to every owner. A consumer's cancellation
releases its ownership but cannot cancel a producer needed by another consumer.
Prediction never publishes a root, and a sensor correction never changes
committed ink or a root already captured for save.

## Scene and query boundary

A borrowed typed scene view exposes composition, stacks, occurrences, source roots,
effects and output context to the common evaluator. An owned scene snapshot may
share that metadata and immutable roots across worker boundaries. Both forms
access the authored stores directly. A warmed source update
changes source generation and damage, with no authored topology rebuild or new
lowering pass. Structural publication atomically supplies new topology and indexes.
A worker that missed its baseline or recreated its device requests a full snapshot.

`Document.scene()` supplies `SceneView` over authored stores and the current
`SceneIndex`, bound to runtime owner and revision. `Document.snapshot()` uses the
default output context; `snapshot_with_context` supplies an explicit captured
context. `SceneSnapshot` retains artwork, index, owner, revision, context, scope
and evaluation offset, excluding working selection and mask inspection.
`SceneScope` selects All, Raw source, RawObjects, Members or EffectInput for an occurrence.
RawObjects and `ArtworkSource::Objects` expose an object layer's internal content
without creating a writable `SourceTarget`; their query dependencies track image
identity, affine placement, interpolation and the owner
and ancestor offsets in document coordinates. Layer opacity, masks and attached
effects remain outside the raw content scope.
Member scopes preserve original offset ancestry while evaluating the selected
contributors through their scoped parents; they do not copy or mutate occurrences.
EffectInput resolves the owner content, descendants and preceding local effects
for an attachment, or the ordinary lower backdrop for an unattached adjustment.
`SceneView.effect_owner`, `attached_effects` and `clipping_base` expose the
published relationships. Structural planners move an owner with its effects and
a clipping base with its run, preserving unrelated targets and world positions.

Queries address raw sources, placed occurrences, scalar coverage, stack composites,
effect inputs or outputs against an immutable scene revision and evaluation
context. Reference queries retain their scope and original occurrence records.
Effect comparison retains an `EffectApplication` value snapshot. Bake/merge
retains the prior evaluated scope and source roots through
destination publication, even after source occurrences leave the live stack.

`ArtworkQuery` and source-analysis keys identify typed effect input scope,
contributing source generations, topology, program/parameter dependencies,
ancestor offsets and captured phases. Occurrence names and control presentation
order do not invalidate pixels; authored stack order remains an evaluation
dependency. A changed upstream source or effective phase invalidates analysis. Captured phases
take priority over elapsed-time fallback. Raw source queries exclude effect phases
from their pixel dependencies.
An effect's own parameter changes retain reusable analysis when its input contract
is unchanged. Candidate acceptance checks document/store owner, activation,
request and relevant scene/source generations; cancelled or stale jobs cannot
install resources. Analysis leases may outlive a live scene while owned by an
accepted snapshot and must release after their final owner.

Cache identity separates decoded resource/interpretation, mutable source revision,
and evaluated occurrence/input/context. Two occurrences with different masks,
placements or backdrops cannot share evaluated pixels merely because they share
source identity. Cache keys do not hold retired authored roots indefinitely.
Exact output and sampling use exact/native paths, never display approximations.
The common evaluator retains existing kernels, fusion, damage windows, material
handling, native precision and display/exact publication order.

## Capture, phases and recovery extension

[`Editor.capture(session_generation, EvaluationContext)`](../../crates/layer-core/src/lib.rs)
returns [`ArtworkCapture`](../../crates/layer-core/src/authored/artwork.rs) with
shared immutable artwork and the captured default output context. Its
[`CaptureCheckpoint`](../../crates/layer-core/src/authored/artwork.rs) binds `owner`, `document`, `session_generation`,
`artwork_generation`, `working_generation` and `edit_checkpoint`.
[`CanvasEngine::capture_artwork`](../../crates/layer-engine/src/canvas.rs) and the
host capture barrier supply the context from the matching successful source
submission. Capture filters removed effects from the supplied phase inventory;
it never reconstructs integrated phases. The caller need not clone history.
Resources are enumerable directly from the capture, independently of ZIP writing.
`Editor::capture_session` freezes working state, bounded Undo/Redo and the next
edit/stroke identities at this same ordered boundary. The private
[`session` codec](../../crates/layer-core/src/package/session.rs) prepares
checkpoint metadata and one resource inventory on a worker without extending the
portable manifest. Historical states share identical record versions and
immutable payload owners. Sparse tile indexes reuse 64-entry metadata chunks,
and immutable image descriptors are interned once across paint and object records;
small strokes do not repeat the whole canvas/photo index in every history entry.
Expansion checks the projected metadata size before cloning shared chunks, then
uses the portable artwork adapters and admission limits. The captured checkpoint
cannot change when a host installs the captured output context.
Reopening independently validates resources, working
targets, reversible history transitions, checkpoint ordering and admission budgets before returning a
complete editor. The manual-save checkpoint remains separate host metadata;
`Editor::validate_checkpoint` rejects identities outside the captured edit lineage.

The output context pairs source roots, effect phases and source-analysis inputs
from one committed boundary. It includes composition/output identity, framing,
working/blend interpretation and delivery intent. Paper is an ordinary Solid Color
effect occurrence; selection and mask-inspection overlays are excluded. Preview generation is optional and
uses this exact context. Admission compares both the capture checkpoint and its
complete evaluation context, including phases when no edit has occurred. Preview
failure cannot discard successfully captured source, acknowledge a newer
checkpoint or require converting source to a bitmap.

Each time-dependent effect carries an effective captured phase in seconds,
addressed by effect identity. Opening seeds its playback clock at the saved phase
and a fresh local elapsed-time origin. Animated playback integrates future elapsed
time at its current rate. A rate edit first advances at the previous rate to the
edit boundary, then installs the new rate. Thus two seconds at rate 1 followed by
three seconds at rate 2 has phase 8, not `elapsed * current_rate = 10`. Nonanimated
effects evaluate their authored time value multiplied by rate. Enabling animation
continues the prior static phase at its boundary; disabling uses the authored
static phase, preserving existing `EffectClock` behavior. Recreating a renderer or
capturing an export never re-derives an integrated phase from total elapsed time.
This is a playback capture contract, not a seekable timeline or animation system.

Manual save reserves its captured checkpoint and acknowledges it only after the
host confirms durable publication. A later live edit remains modified; Undo back
to the acknowledged checkpoint can become clean. Recovery publication uses a
separate token and never changes the manual-save checkpoint or destination.
A failed, cancelled or stale completion cannot acknowledge newer work, retire
another generation's resources or resurrect a closed drawing. Save As and atomic
replacement retain immutable backing ownership for old snapshots and history.

[`artwork_records`](../../crates/layer-core/src/package/artwork_records.rs) and
[`ResourceInventory`](../../crates/layer-core/src/package/resources.rs) select all
authored roots, including hidden and unplaced content. History/session traversal
uses the same immutable owners but selects its own roots.
[`PreparedTransfer`](../../crates/layer-core/src/package/transfer.rs) reuses those
wire adapters to expose metadata and bounded resource payload chunks without ZIP
assembly. Its transient typed-store layout preserves handle slots, including
tombstones, across worker heaps; that layout does not enter a portable package.
Optional working selection uses the shared selection wire adapter outside the
artwork manifest. Verified adoption installs immutable tile, lookup and selection
owners without decoding, hashing or color management on the UI thread. Ancillary
references can retain original encoded bytes while sharing one resource ID with
live authored content.

Private sessions preserve every retained ancillary record and payload, including
non-copy-safe records and subjects temporarily absent during Undo. Portable
save's `edited_retained` filtering does not govern private session data.
[`PreparedSessionTransfer`](../../crates/layer-core/src/package/session_transfer.rs)
carries exact working state and inverse edits between trusted worker heaps using
the same record adapters. Its verified receipts are transient; they never replace
independent validation of bytes read from storage. Native
[`SessionStore`](../../crates/layer-core/src/package/session_store.rs) publishes
immutable resources before checkpoint metadata and retains complete generations
and live readers during cleanup.

Persistence boundaries destructure editor, document, artwork and working fields
exhaustively. Edit transport also matches every edit variant. Adding a field or
variant requires classifying it at those boundaries before the code compiles.
The [session fixture](../../crates/layer-core/src/package/session_tests.rs) compares
all authored records, working state, resource identities and exact checkpoints
through transfer, restart, Undo/Redo and branching; it does not establish host or
performance qualification.

## Regression oracles

These tests define the contracts. Their presence does not establish a passing run
or qualify host behavior and performance.

| Boundary | Existing oracle |
| --- | --- |
| Bake lifetime and composition | [`merge_tests.rs`](../../crates/layer-core/src/merge_tests.rs) and [`scene/stack.rs`](../../crates/layer-render-wgpu/src/scene/stack.rs) |
| Shared roots, selection and history admission | [`history_budget/tests.rs`](../../crates/layer-core/src/history_budget/tests.rs), [`layer_geometry_tests.rs`](../../crates/layer-core/src/layer_geometry_tests.rs) and [`raster/restore_tests.rs`](../../crates/layer-render-wgpu/src/raster/restore_tests.rs) |
| Private session/history and worker transport | [`package/session_tests.rs`](../../crates/layer-core/src/package/session_tests.rs), [`package/session.rs`](../../crates/layer-core/src/package/session.rs) and [`package/session_transfer.rs`](../../crates/layer-core/src/package/session_transfer.rs) |
| Portable codec, verified transfer and exact preview context | [`package/codec/tests.rs`](../../crates/layer-core/src/package/codec/tests.rs), [`package/transfer.rs`](../../crates/layer-core/src/package/transfer.rs) and [`authored/tests.rs`](../../crates/layer-core/src/authored/tests.rs) |
| Groups, masks, native precision and transforms | [`scene/scale/tests.rs`](../../crates/layer-render-wgpu/src/scene/scale/tests.rs), [`effect_tests.rs`](../../crates/layer-render-wgpu/src/scene/scale/effect_tests.rs), [`transform_tests.rs`](../../crates/layer-render-wgpu/src/scene/scale/transform_tests.rs) and [`placement_material_tests.rs`](../../crates/layer-render-wgpu/src/placement_material_tests.rs) |
| Captured phases and source-aware analysis | [`artwork_sample_tests.rs`](../../crates/layer-render-wgpu/src/artwork_sample_tests.rs), [`effect_analysis_lease_tests.rs`](../../crates/layer-render-wgpu/src/effect_analysis_lease_tests.rs) and [`snapshot/tests/local_adjustments.rs`](../../crates/layer-render-wgpu/src/snapshot/tests/local_adjustments.rs) |
| Committed capture and late correction | [`canvas.rs`](../../crates/layer-engine/src/canvas.rs), [`raster/native_tests.rs`](../../crates/layer-render-wgpu/src/raster/native_tests.rs) and [`snapshot/tests.rs`](../../crates/layer-render-wgpu/src/snapshot/tests.rs) |
| Save acknowledgement, recovery and parked owners | [`document_files.rs`](../../crates/layer-ui/src/document_files.rs), [`recovery.rs`](../../crates/layer-ui/src/recovery.rs) and [`document_sessions.rs`](../../crates/layer-ui/src/document_sessions.rs) |

Schema fixtures must cover direct sharing, indirect sharing through reused groups,
retained unplaced shared content, independent sources sharing immutable bytes,
unknown disconnected non-ancillary records, typed-port mismatch, cycles, renamed
and reordered keyed effects, two output contexts and captured phase after a rate
change. Integration tests additionally assert source-only save, selection omission
with working undo retained, resource lifetime after delete/bake/parking, stale
completion rejection and preview failure after valid source capture. Correctness
fixtures do not qualify frame time, allocation, memory or host transport bounds;
those require the plan's matched hardware measurements and host journeys.
