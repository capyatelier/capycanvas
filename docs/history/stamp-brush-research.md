# Stamp brushes: research and design

[Technical documentation](../README.md) · [Design history](README.md)

Research dates: **2026-11-29 to 2026-11-30**, source baseline **`323445218`**.

This record holds the research and decisions for a stamp brush engine that
imports Clip Studio Paint, Procreate and Photoshop brushes, and Krita brushes on
a best-effort basis, and for the brush editor built on it. It describes intended
work, not implemented capabilities. Speed figures were first modelled, then
measured with a standalone GPU prototype on Mali-G52, Mali-G57, Adreno 640 and
Adreno 735 GPUs; the measurements replace the model where they disagree.

## Decisions

- **One stamp engine, one brush model.** Stamping becomes a new brush type beside
  the existing contact brushes. Its settings extend `BrushSnapshot` and
  `BrushMapping` in [`layer-core`](../../crates/layer-core/src/lib.rs) instead of
  adding a second saved brush type. The minimal control set is in
  [the GPU design](stamp-brush-research/03-gpu-design.md#minimal-control-set).
- **Rendering.** Every stamp brush runs an ordered dab loop in small tiles, so
  each accumulation rule stays exact. The loop writes a pooled 16-bit unorm
  stroke buffer. Composition resolves that buffer live, and the layer is written
  in chunks after pen-up. The loop runs in one of two ways:
  - at **tip resolution** when the dab is at least twice the size of its tip
    image, with canvas grain applied at full resolution as it upsamples;
  - at **full resolution** for the rest, four pixels per thread, reading compact
    dab records written per tile.

  Two paths sit beside it: a **stamp mixing path** (a pickup pass and then the
  normal deposit) for colour-mixing brushes, and a **ribbon** path for tips drawn
  along the stroke as a strip. When zoomed out, the live preview evaluates at
  display resolution while accepted ink stays at full resolution every frame; a
  dab-journal catch-up was measured and dropped.

  A swept-integral path and an order-free super-dab were dropped after device
  measurements: tip-resolution tiles are faster than the super-dab and stay
  ordered.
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
spacing and 9000 px/s, after a 3 s warm-up, median of three runs, measured
2026-11-30 (details in
[the GPU design](stamp-brush-research/03-gpu-design.md#device-measurements)):

| GPU (device) | Today's kernel shape | First micro-tiles | Full-resolution tiles | Tip-resolution tiles |
| --- | --- | --- | --- | --- |
| Mali-G57 MC2 (Huion Kamvas Pad 12) | 11.3 ms | 20.7 ms | 10.4 ms | 3.6 ms |
| Adreno 640 (Galaxy Note 10, low-tier phone) | 18.4 ms | 13.4 ms | 5.2 ms | 1.9 ms |

- With a random size and angle and a different Glaze cap on every dab,
  tip-resolution tiles take 4.3 ms on the Mali-G57 and 2.3 ms on the Adreno 640,
  against 11.1 and 5.9 ms at full resolution, within 0.9/255 of exact stamping.
- Tip-resolution tiles hold 1024 px within the low tier's 6 ms half budget on
  both GPUs and serve 43% of real brushes at that size. At 2048 px they take
  13.2 and 7.2 ms.
- Full-resolution tiles, which about a third of real brushes need at 1024 px,
  take 10.4 ms on the Mali-G57 at 2% spacing and 3.3 ms at 10%.
- The low tier's tablet (TCL, Mali-G52) hasn't run these builds yet. Refitted
  cost models still ran 2.6× optimistic on the Mali-G57, so device runs, not
  models, set the budgets.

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
