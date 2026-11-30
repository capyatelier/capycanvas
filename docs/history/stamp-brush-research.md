# Stamp brushes: research and design

[Technical documentation](../README.md) · [Design history](README.md)

Research date: **2026-11-29**, source baseline **`323445218`**.

This record holds the research and decisions for a stamp brush engine that
imports Clip Studio Paint, Procreate and Photoshop brushes, and Krita brushes on
a best-effort basis, and for the brush editor built on it. It describes intended
work, not implemented capabilities. Speed figures were first modelled, then
measured with a standalone GPU prototype on Mali-G52, Mali-G57 and Adreno 735
tablets; the measurements replace the model where they disagree.

## Decisions

- **One stamp engine, one brush model.** Stamping becomes a new brush type beside
  the existing contact brushes. Its settings extend `BrushSnapshot` and
  `BrushMapping` in [`layer-core`](../../crates/layer-core/src/lib.rs) instead of
  adding a second saved brush type. The minimal control set is in
  [the GPU design](stamp-brush-research/03-gpu-design.md#minimal-control-set).
- **Rendering.** Every stamp brush runs an ordered dab loop in small tiles, so
  each accumulation rule stays exact. The loop writes a pooled 16-bit unorm
  stroke buffer. Composition resolves that buffer live and the layer is written
  once at pen-up. Three paths sit beside it:
  - a **super-dab**, which accumulates a frame's dabs at the tip image's own
    resolution, for large magnified tips;
  - a **stamp mixing path**, a pickup pass and then the normal deposit, for
    colour-mixing brushes;
  - a **ribbon** path for tips drawn along the stroke as a strip.

  A swept-integral fast path was dropped after device measurements showed it
  slower and less accurate.

  Previews of stamp strokes evaluate at display resolution when zoomed out.
- **Imports.** Clip Studio first, then Procreate and Photoshop, Krita best effort.
  Every imported brush keeps an import report of what came over exactly, what was
  approximated and what is unsupported.
- **Editor.** Brush Settings is the shared tool form at full depth, opened by
  tapping the selected brush again. It has a drawing pad, an eye column choosing
  the Tool panel's settings, and pen dynamics shown by input. Each brush keeps its
  author's default; your changes are kept, marked per setting and reset to that
  default.
- **Brush library.** Your own and imported brushes become records in the
  workspace store with stable IDs, the author's default, your changes and their
  images stored once by content. A pack imports as one Tool Set; identical
  re-imports add nothing; export can hold every set for a new device.
- **Out of scope.** Physical media (wet paint, watercolour flow) stay in the
  contact engine and its existing work.

## Measured speed

GPU time per frame on the prototype, 1024 px chalk tip with paper grain at 2%
spacing and 9000 px/s, measured 2026-11-29 (details in
[the GPU design](stamp-brush-research/03-gpu-design.md#device-measurements)):

| GPU | Today's kernel shape | Micro-tiles | Super-dab |
| --- | --- | --- | --- |
| Mali-G52 MC2 (low tier) | 17.4 ms | 11.8 ms | 3.6 ms |
| Mali-G57 MC2 | 16.3 ms | 18.2 ms | 3.0 ms |
| Adreno 735 (top tier) | 11.2 ms | 8.3 ms | 1.2 ms |

- The super-dab is 2–9× faster than today. It keeps magnified brushes up to
  1024 px within the low tier's 6 ms half budget; 2048 px takes 10 ms.
- Micro-tiles, which most real brushes need, are only 0.8–1.5× faster at large
  sizes (2.3–4.1× at 30 px). The kernel is bound by reloading dab records, and
  fixing that is the open item that decides the low tier's 1024 px guarantee for
  crisp tips.
- The cost models overestimated device throughput by about 3× on Mali-G52 and 27×
  on Adreno 735 for micro-tiles; they are being recalibrated to these rows.

## Streams

Start with the [desired end state](stamp-brush-research/00-end-state.md): what
the work delivers and how it will be checked.

| # | Stream | File |
| --- | --- | --- |
| 0 | Desired end state and how we will know | [00-end-state.md](stamp-brush-research/00-end-state.md) |
| 1 | How the four apps' stamp engines work, feature matrix and conflicts | [01-app-engines.md](stamp-brush-research/01-app-engines.md) |
| 2 | Brush files: structure, edge cases, and what to add, approximate or reject | [02-brush-files.md](stamp-brush-research/02-brush-files.md) |
| 3 | GPU design, cost model, simulations and colour mixing | [03-gpu-design.md](stamp-brush-research/03-gpu-design.md) |
| 4 | Brush editor and brush management | [04-brush-editor.md](stamp-brush-research/04-brush-editor.md) |
| 5 | Confidence, open questions and legal checks | [05-open-questions.md](stamp-brush-research/05-open-questions.md) |
| 6 | End to end: getting, keeping and moving brushes, and where painters trip up | [06-end-to-end.md](stamp-brush-research/06-end-to-end.md) |

## Licensing of the research itself

The records describe app behaviour and file structure in our own words for
interoperability. They contain no code or tables copied from GPL projects, no
vendor artwork or brush files, and no method for reading protected content.
Formulas are stated as models of observed behaviour.
