# Watercolor engine

[Editor internals](README.md)

A wash is simulated on two grids, introduced in [the engine
whitepaper](../engineering.md#watercolor-two-coupled-solvers). This page follows
the water from the pen to the layer's pixels.

Water is measured per cell, in units where paper holds about 1. The *film* is
the water above what the paper holds. Pigment is stored as absorbance,
−ln(color), in three RGB channels; washes don't use the Kubelka–Munk bands of
the oil brushes. Constants are for 4 px cells.

## Pushing water

<p align="center"><img src="../assets/engine/watercolor-flow.svg" width="880" alt="Water velocity on the 20 px grid at film depths 0.1, 0.3 and 1. During the push, thin film moves only under the brush and deeper water also moves around it. A tenth of a second later the thin film is still and the deep water is still moving."></p>

A lattice cell exchanges water only with its four neighbors, 4 px away. A pen
moving at 1,200 px/s covers 20 px in one step. The coarse grid handles that
distance with one velocity per 20 px cell:

```text
restrict    h = mean film of the 4 px cells it covers
brush       u ← u + d·(0.7·u_pen − u)        d = 1 − 0.5ⁿ, n = contact in 1/240 s
advect      u ← u(x − u)·exp(−Δt/τ)          τ = min(1.5·h², 1) s
confine     u ← u + 0.15·min(h/0.3, 1)²·(N × ω)     N = ∇|ω| / |∇|ω||
viscosity   u ← u + 0.05·∇²u
project     u ← u − ∇q                       12 Jacobi iterations for q
```

Advection is semi-Lagrangian with one bilinear sample: stable at any speed, but
it smooths out eddies. Vorticity confinement puts part of them back. The brush
is a drag toward 70% of the pen's velocity, not an added force. A pen resting on
the paper applies the same drag with a target of zero and brakes the water under
it.

The pressure *q* has a range *ℓ* of 28 px at *h* = 1, 15 px at 0.3 and 6 px at
0.1. The diagram runs the solver at those depths with a 72 px brush at 600 px/s.
Jacobi shrinks the slowest error by 4ℓ²/(4ℓ² + Δx²) per iteration, 0.89 at *h* =
1. After 12 iterations a quarter of that error is left, but it is nearly uniform
across the wash and only the gradient of *q* moves water.

Each dispatch runs two iterations. An 8 × 8 workgroup computes the first for its
own cells and the 32 cells around them in workgroup memory, then reads the
second from there. That halves the passes and barriers and repeats half of the
first iteration.

Pressure responds to the divergence of *u* alone. The solver has no height
field: an uneven puddle left alone creates no coarse flow, and levels through
the paper lattice instead.

## Carrying paint

<p align="center"><img src="../assets/engine/watercolor-carry.svg" width="880" alt="Left: cell c reads f one step upstream and r one step downstream, each from four cells. Right: a band of pigment after 60 steps. Semi-Lagrangian transport has smeared it, MacCormack keeps steeper edges."></p>

The coarse flow moves water and pigment on the 4 px grid, by up to 256 px in a
step. Every move interpolates the paint again, and a second of plain
semi-Lagrangian steps can leave an edge ten cells wide.

A cell moves by *d* = *m*·*u*, where *m* is min(film/0.3, 1)² smoothed by a 5 ×
5 binomial, so paint in the fibers stays where it is. The transport is a
MacCormack scheme:

```text
f  = c(x − d)       one step along the flow, midpoint rule
r  = f(x + d)       the same step back; c − r is twice the error
c′ = c + (f − c) + ½(c − r)     clamped to the four cells f was read from
```

The clamp removes the overshoot that the correction makes at a sharp edge.

*c* is a 32-bit field. Only the two differences are read from half-float copies,
which any GPU can filter in hardware, so their rounding is proportional to the
change. Keeping the fields themselves in half floats takes stochastic rounding
on every write to stop paint from drifting.

Sampling backward does not conserve paint. After the move, each pigment channel
is summed over the moving tiles and scaled by the ratio of the sums before and
after, limited to 0.9–1.1. The correction is global: pigment lost at one end of
a wash returns across all of its moving area. Water is not corrected.

Where a selection or the document edge closes some faces, the path is traced
cell by cell and stops at the first closed face. A fast flow would otherwise
carry paint across a thin unselected strip.

Pigment gets one more offset, ∇(*m*·|*u*|²). It drifts from fast water into slow
water, as tea leaves gather in the middle of a stirred cup.

## Water in the paper

<p align="center"><img src="../assets/engine/watercolor-paper.svg" width="880" alt="Left: a slice through a wash, with paper height, the water each cell holds and the film above it. Right: the share of water at a cell face that bounces back, slows or passes, against film depth."></p>

At its default load a brush leaves up to 1.7 times the water the paper can hold.
The excess has to run while the rest stays put. Each cell of paper height *H*,
from 0 to 1, holds a capacity *C*, and every cell face splits the water arriving
at it three ways:

```text
C = 0.7 + 0.6·(1 − H)                  film = max(w − C, 0)
κ = 0.99 − (0.86 + 0.06·H)·min(film/0.3, 1)
μ = clamp((film/0.45)³, 0.015, 1)

bounces  κ          slows  (1 − κ)(1 − μ)          passes  (1 − κ)·μ
```

*κ* and *film* are averages of the two cells. The cube is how a thin viscous
film's flow depends on its depth. Slowed water joins the rest population, which
is not stored: it is the cell's water minus its four moving populations.

The edge of a wash is pinned. A dry cell opens only when

```text
film + 0.2·(H_wet − H_dry)
    > 0.7·(0.4 + 1.2·H_dry)·(1.6 − 0.176·(sides + 0.7·corners))
```

where *sides* and *corners* count its wet neighbors. On average paper a straight
front holds back 0.82 of film, and a notch wet on three sides floods at 0.40.
The wash fills its notches before it advances, and runs along the valleys. An
opened face passes half of the water that reaches it.

Each cell evaluates its own four faces, with no buffer of edges between them.
Both sides of a face must reach the same decision, and they call one function
with the same inputs. Two separate sums of the same terms round differently, and
near the threshold one cell would release water that its neighbor refuses.

The collision relaxes toward a linear equilibrium, *ρ*/3 at rest and (*ρ*/6)(1 +
3**c**·**u**) in each direction, at rate 1.25, and at 1.6 for the energy moment
(−4, 1, 1, 1, 1). Cells of 8 px use a quarter of the directional weight, which
keeps the spreading rate the same in pixels.

Water evaporates at 0.075 per second. Each dry side of a cell adds 15%.

## Moving and settling pigment

A fraction *φ* = smoothstep(0.6, 1, *w*/*C*) of a cell's pigment is suspended
and the rest clings to the fibers. With *J* the net water through a face and *S*
= *φ*·pigment/*w* the suspended concentration, the face carries

```text
F = (J/R)·S_upstream + D·(S_here − S_there)

R = 1 + 1.5·(1 − min(film/0.3, 1)²)
D = 0.005·min(film, 0.8) + 0.5·|J| + 0.02·min(film/0.3, 1)³/(1 + 2·ΣS)
    at most 0.2·w
```

*R* is a retardation factor, as in chromatography. In a thin film it is up to
2.5, and pigment falls behind the water. It is 1 in a puddle and under the
moving brush.

A cell may give away at most 90% of its pigment in a step. It packs its four
outflows into 16-bit floats, rounded down, and both cells of a face read the
packed value. The donor subtracts exactly what the neighbor adds.

Below 0.05 of water the cell's pigment locks into a separate deposit. New water
lifts it again, up to 0.8% per step under a film of 0.6 or more, which returns
half of it in 1.4 seconds.

## A brush that runs out

<p align="center"><img src="../assets/engine/watercolor-sum.svg" width="880" alt="Three floating point amounts add their 24-bit mantissas into a register of ten 32-bit words, each at the place its exponent gives."></p>

A 512 px brush touches about 13,000 cells at once. Each cell exchanges water and
pigment with the same finite brush, and no GPU thread knows what the others have
taken.

Each dab therefore runs in three rounds. Every cell first states its *demand*.
One invocation compares the totals with what the brush holds, and with the room
it has for returning water, and writes a *budget*: scales of at most 1. The
cells then apply the scaled exchange. A cell moves toward the brush's saturation
by 1 − (1 − *r*)ⁿ for *n* samples of contact. For a given target, one long
contact and several short ones give the same result.

WGSL has no floating-point atomics, and a float total would round differently
whenever the workgroups finished in another order. Each 8 × 8 workgroup adds its
own cells in a fixed order, and the workgroup sums are then added exactly. The
total is a 320-bit integer in ten atomic words. An f32's mantissa is shifted to
the place its exponent gives and added to the one or two words it falls on, and
a carry moves to the next. Finite f32 values span 277 bits; the other 43 hold
carries and the sign. The result is rounded to f32 once, half to even.

The paint on the tip is updated after every dab. With one update per frame, a
slow frame picks up color many times with the same tip and then releases it
downstream as a pale and a dark band.

A moving tip also pushes film sideways and combs it along six bristle traces.
Neither moves the water held in the fibers, except that the bristles of a brush
drier than the paper draw on it. Moving that water every time leaves a pale
track where a stroke crosses an older wash.

Done one at a time, each dab costs at least ten dispatches, and on some mobile
GPUs a small brush spends more on starting them than on its cells. Consecutive
dabs on a straight, steady run join into one swept contact, up to one cell of
travel, or a quarter of the tip's half-width if that is longer. Up to 48 of
these are then solved in order by a single workgroup looping over a buffer of at
most 1,536 cells.

## From cells to pixels

<p align="center"><img src="../assets/engine/watercolor-pixels.svg" width="880" alt="Left: pigment on 4 px cells. Middle: the pixels of each cell that the brush touched, and those the water reached later. Right: the layer pixels, with the density of the cells inside the shape of the mask."></p>

A 2 px line covers half the width of a cell. Each cell keeps two words with two
bits for each of its 16 pixels: how much of the pixel a fine tip touched, and
how far the wash and the selection allow paint there. On 8 px cells an entry
covers 2 × 2 px. Fifteen times a second, spreading water adds pixels to the
second word where

```text
w(pixel)/(0.21·C) + ½·(H(pixel) − ½) > 1
```

The bake turns cells into color. *b* is min(1.4·*w*/*C*, 1) at the cell's
wettest, blurred with a nine-cell binomial, or 0.9 of a three-cell one where
that is larger. The settled part of *D* includes pigment on the fibers, and
*rgb* is premultiplied:

```text
edge  = smoothstep(0.42, 0.58, b + 0.35·(H(pixel) − ½))
α     = max(min(touched, allowed), edge·allowed)
grain = 1 + 0.64·(½ − H(pixel)), divided by its value for the cell
D     = settled·grain + suspended·(1 + 0.3·min(w/C, 1))
T     = 1 + α·(exp(−D) − 1)
rgb′  = rgb·T + (1 − a)·(T − min T)          a′ = a + (1 − a)·(1 − min T)
```

A dry brush adds a second edge term from its own coverage. *T* is Beer–Lambert
transmittance per channel. Over existing paint the last line is a glaze. On an
empty layer it gives the smallest alpha that shows the exact tint over white.

*D* is interpolated between cells, weighted by wetness so that dry neighbors
don't dilute it. A partly painted cell first scales its density up to its
painted area. Scaling after the interpolation would divide a dense neighbor's
pigment by a grazed cell's small area and print black pixels along fine strokes.

*rgb* and *a* come from a copy of the tile made when the wash first reaches it.
Every bake starts from that copy, however often the tile is redrawn.

Each step returns a bound on the visible change per tile. A tile is redrawn once
the accumulated bound passes 1/512, or after eight frames with any change.

## State per tile

| Field | Format | Copies |
| --- | --- | --- |
| Water and suspended RGB absorbance | RGBA32F | 2 |
| Four moving populations | RGBA32F | 2 |
| Settled RGB absorbance, peak saturation | RGBA32F | 2 |
| Allowed pixels, 16 × 2 bits | R32U | 2 |
| Touched pixels, dry-brush coverage | RG32U | 1 |
| Paper height, open faces, wet neighbors | RG32U | 2 |
| Pigment and water through each face | RGBA32U | 2 |
| Transport scratch | RGBA16F | 3 |

With the smaller fields, a 256 px tile of 4 px cells takes about 0.9 MiB, plus 1
MiB for the copy of the layer beneath it. With 8 px cells the simulation needs
about a quarter of that. Tiles live in slots of one atlas. Each slot has a
one-cell border holding its neighbors' edge cells, and the kernels read across a
seam without looking up a tile.

A wet cell within 32 px of a tile's edge requests the neighbor. Water spreads at
most one cell per step through the lattice, which leaves eight steps for the
request to reach the CPU. A tile is skipped after two dry steps while no
neighbor is wet along the shared edge.

## Keeping time

The lattice constants are calibrated for a step of 1/60 s. A longer step would
change how far a wash spreads. When the GPU is late, missed steps are dropped
and the wash slows down.

GPU timestamps give the cost of a step per tile, or completion times where there
are none. Eight late frames in a row drop every fourth step, and eight more
every second one. If one step no longer fits in a frame's spare time, steps run
every second or third frame of a 60 Hz display. A stroke that starts when a full
step is predicted not to fit turns the coarse solver off for its wash. The brush
then lays, lifts and combs paint, and water still spreads and dries, but a push
no longer travels. A later stroke turns it back on when the full step fits in
80% of the spare time.

Layer writes have their own budget of 12 tiles per frame. A late frame halves
it, down to 2, and each frame on time adds one, up to 36. Tiles with fresh ink
are always written.

A Drying time setting of *T* seconds scales evaporation by 20/*T*, for *T* from
3 to 300. The two timers that freeze a wash, half a second dry and 20 seconds
without new paint, scale with it. A fixed 20-second timer would freeze a
five-minute wash while it was still wet. After a wash freezes, its tiles are
written a last time and its simulation is released. Later strokes glaze over it
as ordinary pixels.

## Undo in a moving wash

Pixels alone can't resume a wash. When history captures a layer that is still
flowing, the renderer also copies its fields to a GPU buffer: 64 bytes per cell,
256 KiB for a tile of 4 px cells, plus the coarse velocity. Everything else is
derived and rebuilt. The last four copies are kept, within 64 MiB.

Undo looks for the copy that matches the restored pixels. If there is one, the
wash continues from that moment, with a time offset that keeps its spreading on
the same steps. Otherwise the layer returns to its pixels, dry. Files store only
the pixels.

## Where the code is

| File | Contents |
| --- | --- |
| [coarse.wgsl](../../crates/layer-render-wgpu/src/watercolor/coarse.wgsl), [coarse.rs](../../crates/layer-render-wgpu/src/watercolor/coarse.rs) | Coarse solver, transport on the 4 px grid |
| [sim.wgsl](../../crates/layer-render-wgpu/src/watercolor/sim.wgsl) | Paper lattice, pigment, brush exchange, growth, bake |
| [ribbon.wgsl](../../crates/layer-render-wgpu/src/watercolor/ribbon.wgsl) | Ordered solve for small brushes |
| [mod.rs](../../crates/layer-render-wgpu/src/watercolor/mod.rs) | Atlas, formats, pass order |
| [wet.rs](../../crates/layer-render-wgpu/src/watercolor/wet.rs) | Swept contacts, pacing, freezing, checkpoints |
| [timeline.rs](../../crates/layer-render-wgpu/src/watercolor/timeline.rs), [history.rs](../../crates/layer-render-wgpu/src/watercolor/history.rs) | Paper clock, copied fields |
| [frame.rs](../../crates/layer-render-wgpu/src/watercolor/frame.rs) | Planning a frame, writing tiles into the layer |
| [wet.rs](../../crates/layer-engine/src/wet.rs) | When a wash is captured, handed over or resumed |
