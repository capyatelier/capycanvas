# Design history

[Technical documentation](../README.md)

These records hold research and design decisions that explain why the current
design is the way it is, or that inform planned work. Their claims apply to when
they were written; check the code and the current guides before relying on them.
Progress notes, validation reports and other work records are not committed
([writing](../development/writing.md)).

## Research

- [Saved data compatibility](saved-data-compatibility.md): design and precedents at 1.0.15.
- [Physical paint runtime cost](physical-paint-runtime-cost.md): calculations and
  break-even conditions for local brush updates and continuously flowing paint.
- [Capy file format: compatibility, containers and future artwork types](capy-format-foundation.md).
- [One authored graph for layers and nodes](authored-graph-research.md): artist workflows,
  stack semantics, compositor feasibility and proposed validation gates.
- [Photo editing: user journeys, gap audit and build list](photo-editing-research.md),
  with its [source reports](photo-editing-research).
- [PSD import and layer styles](psd-and-layer-styles-research.md): PhotoCraft reuse,
  how Photoshop composites layer styles, the proposed composited effects and
  their collapsed badge and Properties UI.
- [PSD import compatibility](psd-import-compatibility-research.md): what PSDs from
  Photoshop, Illustrator, Fresco and other apps contain, how about thirty importers
  degrade, where each PSD capability fits in Capy's model, the gaps ranked by
  impact, the open format decisions, and PhotoCraft's layer model and
  compositor, with its [source reports](psd-import-compatibility).
- [Vector drawing and editing](vector-drawing-research.md).
- [Vector layers: research, code audit and design](vector-layers-research.md):
  the object model, file format, rendering and tools for vector lines and fills,
  with its [source reports](vector-layers-research).
- [Object content extensions: format audits and later additions](object-content-extensions-research.md):
  whether the format grows into full SVG editing and the shapes, text and comic
  elements of other editors and painting apps, the reader fixes and model changes
  that made it so, and the slot each later feature uses, with its
  [source reports](object-content-extensions).
- [Stamp brushes: research and design](stamp-brush-research.md): how Clip Studio,
  Procreate, Photoshop and Krita stamp brushes work, what their brush files
  contain, a GPU design and cost model for a stamp engine, colour mixing, and the
  brush editor and brush management, with its [streams](stamp-brush-research).
- [Vector layer performance](vector-performance-research.md): scale targets,
  lessons from Vello, Graphite, Inkscape, Chromium, WebRender and other editors,
  and the data structures, coverage kernel, caching, gesture and panel rules
  that keep large vector layers fast on the tier devices, with its
  [source reports](vector-performance-research).
- [Layers: illustration workflows and panel design](layers-research.md).
- [Shared GPU UI framework plan](ui-framework-plan.md) and the [Linux GPU UI migration plan](ui-linux-migration-plan.md): the staged plan that
  replaced the per-platform UIs with `ctk`, with its gates and predictions as written.
- [GPU UI framework research](ui-framework-research.md): how GTK, Chromium,
  Flutter, HWUI and Core Animation keep UI motion fast, the Rust UI libraries
  compared, and the `wgpu` changes a shared GPU UI needs.
- [Professional illustration and manga gaps](illustration-manga-gap-audit.md):
  current capabilities and recommended behavior, with detailed daily-editing and
  enclosed-region coloring priorities.
- [32-bit float HDR layers](float32-hdr-scope.md): the scope agreed before they were built.
- [Color palettes](color-palettes-research.md).
- [File thumbnails for drawings](file-thumbnails-research.md): how `.capy`
  drawings can show their artwork in file managers and open dialogs on each host.
- [X11 session support](x11-session-support.md): why the Linux client needs
  Wayland, the texture path X11 would need, the components it touches, the
  features that stay Wayland-only and the recommended next step.

## Design records

- [Reducing rebuilds of renderer-independent session code](session-rebuilds.md)
  examines how two hosts compile the same UI methods and proposes a zoom experiment.
- [Display consistency follow-ups](perf_followups/display-consistency-followups.md): the
  stale-tile investigation's invariants, test tools, release gate and open work.
- [Memory follow-ups](perf_followups/memory-followups.md): memory work designed or
  written but not shipped, with its evidence, agreed design and what is left to verify.
- [Renderer follow-ups after the release blockers](perf_followups/renderer-followups.md):
  ledger accuracy, frame loops that are not hangs, reduced-display polish, speed
  rows below the release bar and tests to make deterministic, each with its code.
- [Memory model: known issues and redesign requirements](memory-model-redesign.md):
  issues open at the release of the renderer memory model, why its design needs
  to be redone, and what the next design must guarantee.
- [Brush design records](brushes/README.md): accepted equations, authoring controls
  and decision history for brush families, beginning with analytic dry media.
- [Object layers: GA contract and long-term design](object-layer-ga-design.md):
  image objects, paint-grid constraints, scalable rendering, tools and format cleanup.
- [Layer clipping and effect attachment](layer-clipping-and-effects.md): common
  bases, owner-local effects, compact connections and shared drop planning.
- [Photo editing M2–M4](photo-editing-m2-m4.md): the decisions, design notes
  and steps of the quick wins, foundations and retouching milestones.
- [Pencil, charcoal and ink brush redesign](dry-media-brush-design.md).
- [GTK and Wayland canvas subsurface](wayland-subsurface-feasibility.md).
- [Large Vulkan allocations in bundled GTK](gtk-vulkan-allocation-reuse.md): why the
  runtime reuses large GSK allocations, the alternatives and upstream GTK's direction.
- [Vulkan rendering with native Windows presentation](windows-vulkan-presentation.md),
  a deferred candidate.
- [Magic Wand and Fill on gigapixel drawings](large-region-tools.md): why both refuse
  drawings above about 107 MP, and the deferred design for a window around the tap.
