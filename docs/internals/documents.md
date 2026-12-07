# Documents and edits

[Technical documentation](../README.md) · [Architecture](../architecture.md)

The document records enough information to reconstruct an editable drawing. It
is separate from the GPU textures used to display it and from the workspace used
to edit it. This distinction matters when implementing undo, saving a project or
recreating a renderer.

Parking or suspending a drawing clears its source-aware analysis tasks.
Window-state adoption and renderer replacement reset those tasks without
sending commands to a retired renderer. Analysis resumes after a live renderer
is attached.

## Artwork and history

[`Document`](../../crates/layer-core/src/lib.rs) owns typed authored stores and
working state. A stack owns ordered occurrence handles. An occurrence owns its
name, integer offset and composition properties, and refers to a paint source,
object layer, child stack, effect application or saved selection. Paper is a fill
effect occurrence pinned to the bottom of the root stack. Paint and coverage sources
own immutable raster roots; masks bind a coverage source to an occurrence.
Working selection, image selection, the canvas view origin and explicit
`SourceTarget` belong to working state.
[Authored records](../reference/authored-model.md) define these ownership rules.

`SceneView` lends those records and their derived membership index directly to
the existing stack evaluator. `SceneSnapshot` retains immutable roots, scope and
evaluation context for previews, bakes, export and source-aware analysis.
A raw source scope reads source pixels independently of occurrence opacity,
visibility or blending, while preserving the source's position.

With an unmasked filter selected, a stroke paints the first artwork layer below
it in the same group, or its attached effect owner. An unmasked fill instead uses
the nearest artwork layer above it; a layer inside a group is not a fallback.
A selected filter or fill with a mask paints its own mask. Groups, locked bases
and selection layers refuse with a reason (`Document::try_drawing_target`).
An empty stack stays valid.

New documents contain an empty paint layer above a white [Paper](../development/paper.md)
fill. Paper can be renamed, hidden or deleted; it cannot be masked, reordered,
grouped or duplicated. Adding Paper places it below all root layers, regardless
of the selection; adding it again selects the existing sheet. Its thumbnail
shows its color over the checkerboard. Flatten and
Merge Visible keep the bottom Paper as a separate layer.

Paint layers, object layers and groups are positioned only by signed integer
offsets that accumulate through their parents; a mask adds its own offset, plus
its owner's when linked. Pixel writers use `validate_content_write` and the
target's integer offset. Explicit local extents stay fixed when a capture grows
its virtual canvas; paint grows through the shared extent planner when the real
canvas changes.

`layer_move_targets` normalizes selected roots, and `move_layers_edit` moves them
by whole pixels in one history edit; masks follow the linkage rule. Other paint
transforms are destructive: `exact_layer_transform_plan` permutes samples for
exact flips and quarter turns, and `layer_transform_plan` resamples the current
content once, together with a linked mask, on a bounded worker job. A Distort or
Warp only needs to be valid over the content it moves. Groups and several layers
move by whole pixels only. Canceled and unchanged transforms preserve both
history directions.

Effect layers hold filters in the layer stack. An adjustment transforms the
combined image below it within its group. An attached adjustment instead processes
one paint layer, object layer or isolated group; local effects run bottom-to-top after the
owner's mask and before its outer clipping. Clipped content shares the first
eligible unclipped base below it, including that base's completed effects.
Hidden effects bypass processing without changing owners. An unattached
adjustment cannot split a clipping run. A generator effect instead produces
content that is composited as a layer. Masks and opacity control where and how
strongly an effect applies.

Solid Color and Gradient Fill appear in Filter › Fill and Layer › New. They
start without a mask. An active selection becomes the new fill's mask and is
consumed in the same undo step; undo restores the selection. Replacing a fill
through the filter drawer preserves its existing mask or its absence.

### Groups and Pass Through

A group is isolated by default: its layers composite over transparency, and that
result goes over the layers below with the group's blend mode, opacity and mask.
**Pass Through**, a blend mode only groups can use (`LayerBlend::PassThrough`),
composites the group's layers onto the layers below it instead, as if they were
not grouped. A non-Normal layer inside blends with the layers below the group, and
an adjustment inside changes everything below it up to the nearest isolated group
([`isolated_scope`, `backdrop_layers`](../../crates/layer-core/src/layers.rs)).
The group's opacity and mask fade between what lies below and that result,
`lerp(below, result, opacity × mask)`. Pass-through groups cannot clip or serve as
clipping bases or effect owners. Isolating a Pass Through group makes it Normal,
and the shared group-mode edit refuses Pass Through while these relationships
need isolation.
An explicit isolate-and-attach edit performs both changes in one undo step.

Empty new groups are isolated Normal groups unless the
[Use Pass Through for new groups](../ui/settings.md) preference is on. Grouping
existing rows uses Pass Through when their blend modes or standalone adjustments
need the existing backdrop. Checked roots must share a parent; their displayed
order is retained inside the new group.
Ungroup keeps the image, so it needs a group at full opacity, with no mask and
without clipping or attached effects or dependent clips, that is either Pass
Through, holding any layers, or Normal, holding
only Normal layers without standalone adjustments. Deleting an expanded group
uses these same rules to preserve unchecked children; deleting a collapsed group
includes its subtree. Unchecked clips and attached effects survive owner deletion
as independent layers. A referenced adjustment inside a Pass Through group keeps what
lies below the group in the reference composite.

### Blending

A document's **Blending** (`Composition.blend`) sets how its layers combine:
- **Perceptual**, like Photoshop and Clip Studio Paint: opacity, masks, groups,
  clipping and blend modes work on the document's encoded values, so black at
  50% over white is middle gray (8-bit 128) and Soft Light follows Photoshop's
  formula. Brush dabs, brush blend modes, healing's tone match and the
  retouching filters (Gaussian Blur, Unsharp Mask, High Pass and similar) work
  on encoded values too. New 8- and 16-bit documents and photos opened as
  documents start Perceptual.
- **Linear light**, physically based: layers combine in linear document RGB.
  Float documents always blend this way. An omitted wire blend value means Linear.

Painted pixels keep their values either way; only their combination changes
([blend space](rendering.md#blend-space)). **Image ▸ Blending** switches it in
one undo step (a composition record edit), refused at float depth with "Float
documents blend in linear light". Converting a document to float makes it
Linear in the same step, and undo restores both. Paint color mixing follows each
brush's Color mixing choice instead, and resampling, Liquify and filters that
model light, such as Vignette and Bloom, stay linear.

### Merging layers

Merge Down, Merge Group, Merge Visible, Flatten Image and Stamp Visible, in the
Layer menu and the layer's menu, replace layers with one new paint layer in one
undo step ([`merge.rs`](../../crates/layer-core/src/merge.rs)). The new layer has
full opacity, Normal blending and no mask. It takes the place, name and clipping
of the layer it replaces, and references move to it. Object layers and placed
photos become ordinary document pixels.

- **Merge Down** merges the active layer into the artwork layer below it in its
  group. Both must be visible, unlocked and Normal, and the layer below must hold
  pixels or generated content, rather than an adjustment. A clipped layer below takes only a
  layer clipped to the same base. A clipping base instead merges its visible
  clipped layers and their local effects into itself (Merge Clipped Layers), as
  does an effect attached to a member of that run. An unattached adjustment applies to the layer below only
  (Apply Effect to Layer Below), so whatever else lies below no longer takes it.
- **Merge Group** composites a visible group, with its mask, into one layer that
  keeps the group's blend mode and opacity. Hidden layers inside are discarded. A
  Pass Through group is composited isolated into a Normal layer, as in Photoshop,
  so layers inside that blended with those below can look different.
- Every merge composites in the document's Blending, so the result looks as the
  layers did.
- **Merge Visible** composites the visible layers over transparency. Hidden
  layers stay; hidden layers clipped to a merged base are released. Visible
  fills, including Paper, participate in the composite.
- **Flatten Image** does the same, then discards hidden layers. When it would
  discard hidden layers, it asks first through the canvas notice.
- **Stamp Visible** adds the visible image as a new top layer and keeps every
  layer.

Locks block every merge except Stamp Visible, and a group that holds Selection
Layers must give them up first. A merge is refused with a reason when its result
would exceed the 1 GiB publication limit or its undo step would not fit the
history budget. Every merge keeps pixels outside the canvas: the result covers
everything the merged layers can draw, including images placed beyond it and the
reach of their filters, on whole tiles from the canvas origin, and also the
canvas when that still fits, so the result can be painted across it. Fills reach
the canvas they are defined on; filters that resample the whole image stay
within what they resample. A merge whose filter reaches too far to represent is
refused rather than cut off at the canvas.

### Object layers and paint

**Convert to Object Layer** turns the active paint layer into an object layer
holding one image of its current appearance, painted edits and settled wet paint
included, at the same place. The layer keeps its name, opacity, blending, mask,
clipping and filters. An untouched photo keeps its own image and color
interpretation; edited paint becomes an image in the document's color.
**Rasterize Layer** turns the active object layer back into paint: its source
at the document's pixel grid, including pixels beyond the canvas. The
layer's mask, filters, opacity and blending stay on the layer and apply once,
as before. A hidden layer rasterizes the content it would show. On an object layer,
**Rasterize and Apply Mask** replaces Apply Mask and bakes the mask into the
pixels too. Each is one undo step and refuses, changing nothing, when the result
would exceed the editor's limits ([`conversions.rs`](../../crates/layer-core/src/conversions.rs)).

Object layers are read like other artwork: they can be references, clipping
bases, Select Layer Opacity sources, Wand and Fill Editing sources, merged, and
copied as pixels with a selection tool. Brushes, fills, Fill Selection, Clear
Layer, clearing and cutting pixels, Cut Selection to Layer and Frequency
Separation need paint: on an object layer they change nothing and raise one notice
offering Add Mask (or Edit Mask), New Paint Layer and Rasterize Layer
([`notices.rs`](../../crates/layer-ui/src/notices.rs)).
Repair Source Profile on an object layer repairs the selected image only; other
layers and images that share its pixels keep their interpretation.

### Retouching layers

**New Dodge & Burn Layer**, in Layer › New, adds a Soft Light layer named Dodge &
Burn above the active layer and the layers clipped to it, in its group, filled
with the gray Soft Light leaves unchanged: in Perceptual documents the value
stored as 8-bit 128 or 16-bit 32768, in Linear-light ones linear 0.5
(`Document::soft_light_neutral` in
[`retouch_layers.rs`](../../crates/layer-core/src/retouch_layers.rs)). White paint
on it lightens the image below and black paint darkens it. Inserting, filling
and activating the layer are one undo step.

**Frequency Separation…**, in the Filter menu, splits the active paint layer.
Its dialog sets a Radius, the radius of the Gaussian Blur filter, and the canvas
previews that blur while the document stays as it is; Cancel leaves nothing, and
an edit of the drawing closes the dialog. Apply inserts, in one undo step, an
isolated Normal group named Frequency Separation directly above the layer, with
its opacity and clipping, holding Low, the layer blurred, and above it High,
High Pass at half strength against the same blur, in Linear Light. The layer
stays below the group, hidden, as Affinity Photo keeps its original. Both are
baked from the layer's pixels and mask over the canvas, so pixels outside the
canvas are left out. The group is isolated whatever the
[Use Pass Through for new groups](../ui/settings.md) preference says.

High and Low add up to the layer again, within two codes at 8 and 16 bits,
because they share one blur and Linear Light adds encoded values. That holds only
when layers blend perceptually, so the command is refused in Linear-light and
float documents with "Frequency Separation needs Perceptual blending. Change it
in Image ▸ Blending." It also needs a visible, Normal paint layer outside a
locked group.

A `Stroke` stores real pen samples and a `BrushSnapshot`, which captures the brush
settings used for that stroke. Committed sample storage is shared rather than
copied whenever history changes, and later sensor corrections never change it.

`Editor` applies `Edit` values and retains the reverse operations for undo/redo.
Fills, figures, transforms and mask operations preserve their ordering and source
coverage so reconstruction does not silently depend on the current selection or
brush. The GPU renderer can therefore rebuild the visible image from the document
and its source assets when necessary.

Workspace movement has a separate history. Moving a toolbar should not occupy
the same undo stack as an ink stroke, and changing the camera should not mark the
artwork as modified.

## Editable projects

An immutable `ArtworkCapture` retains the authored roots, output evaluation
context and exact editor checkpoint. `PreparedPackage` visits their resources and
writes the portable `.capy` manifest and lossless payloads. Imported originals,
embedded filter definitions, profiles, material state and saved selections remain
editable after reopening. Source data can be saved without rendering a preview.

The manifest excludes GPU handles, preferences, working selection and undo
history. Shared file admission validates the artwork and color interpretation
before renderer preparation. Unsupported artwork stays a preserved package with
its original bytes and any separately verified preview; it cannot silently
replace an editable document. See [project saving](../reference/project-format.md)
and the [wire contract](../reference/capy-package.md).

## File operations

The session's [document-file state](../../crates/layer-ui/src/document_files.rs)
tracks the current location, unsaved changes and outstanding requests. The client
performs native file access and returns a result to the session.

A save captures a particular document checkpoint. If painting continues during
the write, completion marks only that checkpoint as saved. Later edits remain
unsaved. Undoing back to a saved state can clear the modified indicator; comparing
only a monotonically increasing revision number would get that case wrong.
Saving during a stroke on a wet Watercolor layer waits for that pen-up and saves
the whole stroke with the checkpoint after it.

Opening first validates the project and prepares its GPU dependencies. The host
must preserve the existing document if that work fails. Closing coordinates Save,
Discard and Cancel with any pending edits or write operation.

Export requests carry their drawing owner and activation epoch. The host stages
the validated concrete recipe and destination through `prepare_export`; only
successful completion publishes them as that drawing's last export. Cancelled,
failed and stale completions cannot replace it. Export Again uses the same
request and worker with that recipe and destination, capturing fresh artwork on
each invocation. The transport checks current destination access and aliases of
the editable master before publication. Export never advances a save checkpoint.

The remembered export belongs to `DocumentFiles`: parked tabs and renderer
recreation retain it, while a fresh or reopened drawing resets it. It is absent
from artwork and settings serialization. Tab views expose its opaque
`export_uri` so Web retains the corresponding file handle for exactly that
drawing's lifetime. See [Export Again](../ui/color-management.md#export-again)
for destination fallback behavior.

The policy is shared, but the transports differ. Linux uses the desktop portal's file
chooser and local atomic replacement; Android uses document providers; Apple uses native file
services. Windows implements native project dialogs and PNG export, while the
web client uses browser file access and downloads. See the
[platform guides](../platforms/README.md) before assuming a workflow is available
or fully validated on a particular client.

[Session recovery](session-recovery.md) preserves open drawings, working state and
bounded undo/redo independently of manual saves. Restart restores the session;
explicit close removes a drawing. Recovery preserves the manual-save checkpoint
so Undo and the modified indicator retain their meaning.
