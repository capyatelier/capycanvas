# Object selection

[Editor internals](README.md)

With Snap on, a Paint selection stroke selects the object it was painted over, or
takes it off. A neural network says which pixels belong to the object, and an
energy minimization then places the edge to the pixel. Both run on the device's
GPU between canvas frames.

The network has 8.4 million weights in a 4.8 MB file. It starts from
[MobileSAM](https://github.com/ChaoningZhang/MobileSAM), a small Segment Anything
model, and changes three things: it can see which area was painted, its answers
use finer picture detail, and its decoder is smaller. The
[training guide](../../tools/selection-model/README.md) has the scripts, the
pictures and the scores.

## One reading, many strokes

<p align="center"><img src="../assets/engine/object-selection-network.svg" width="880" alt="The picture encoder shrinks a view of S by S pixels through grids of S/4, S/8 and S/16 cells. The decoder reads the last grid and the stroke, grows the result back to S/4 with links from the finer encoder grids, and returns four guesses."></p>

The network reads a view: the page or part of it, scaled so that its longer side
is *S* = 384, 640 or 768 px. An encoder turns the view into features without
knowing about the stroke, and a decoder answers the stroke from them. The app
keeps the eight latest readings, so a correction on the same view costs only the
decoder, a twentieth of the work.

| Part | Grid | Channels | Layers | Weights | Multiplications, *S* = 640 |
| --- | --- | ---: | --- | ---: | ---: |
| Stem | *S*/4 | 64 | 2 convolutions, stride 2 | 19 k | 0.56 G |
| Stage 1 | *S*/4 | 64 | 2 inverted bottlenecks, 4× wide | 70 k | 1.80 G |
| Stage 2 | *S*/8 | 128 | 2 attention blocks, 4 heads, window 7 | 0.40 M | 2.77 G |
| Stage 3 | *S*/16 | 160 | 6 attention blocks, 5 heads, window 14 | 1.87 M | 3.70 G |
| Stage 4 | *S*/16 | 320 | 2 attention blocks, 10 heads, window 7 | 2.47 M | 4.15 G |
| Merges between stages | | | 1 × 1, depthwise 3 × 3, 1 × 1 | 0.23 M | 0.74 G |
| Neck | *S*/16 | 256 | 1 × 1, 3 × 3 | 0.67 M | 1.07 G |
| Links to the decoder | *S*/8, *S*/4 | 64, 32 | 1 × 1 | 10 k | 0.11 G |
| Stroke inputs | *S*/4 to *S*/16 | 256 | 6 small convolutions, point vectors | 22 k | 0.03 G |
| Decoder | *S*/16 to *S*/4 | 256 to 32 | 2 two-way layers, 2 enlargements | 2.48 M | 0.73 G |
| Outline part, for the lassos | *S*/4 to *S* | 48 to 16 | 2 enlargements, 3 convolutions | 0.12 M | 1.60 G |

A 16 px cell can hold a whole strap or a gap between two fingers, and Segment
Anything's decoder sees nothing finer. Two links add the encoder's
$`S/8`$ and $`S/4`$ features while the decoder enlarges its picture cells *P*:

```math
U_8 = \mathrm{GELU}\big(\mathrm{LN}(\mathrm{up}_2(P) + A_8 E_8)\big) \qquad
U_4 = \mathrm{GELU}\big(\mathrm{up}_2(U_8) + A_4 E_4\big)
```

$`\mathrm{up}_2`$ is a 2 × 2 transposed convolution and *A* a 1 × 1 convolution.
*A* starts at zero, so training begins with exactly the answers of the original
network. The feed-forward layers in the decoder went from 2,048 to 512 wide, which
removed 1.6 million weights.

A view that isn't square is rounded up to whole 16 px cells, not padded to a
square. A 3:2 page costs two thirds of the table.

## Attention in windows

<p align="center"><img src="../assets/engine/object-selection-attention.svg" width="880" alt="A grid of 40 by 40 cells in windows of 14 by 14, with one cell and its window marked. The learned bias of one head by row and column distance, strongest a few cells away in the same column or row. A strip of 4-bit weights multiplied with eight cells at once."></p>

Stages 2 to 4 are TinyViT blocks. A cell attends to the cells of its window, a
depthwise convolution carries information across window borders, and a feed-forward
layer mixes channels:

```math
y = \mathrm{DW}_{3\times3}\big(x + \mathrm{Attn}(\mathrm{LN}\,x)\big) \qquad
x' = y + W_2\,\mathrm{GELU}(W_1\,\mathrm{LN}\,y)
```

```math
\mathrm{Attn}_h(i) = \sum_{j \in \mathrm{window}(i)} \mathrm{softmax}_j\!\left(\frac{q_i \cdot k_j}{\sqrt{32}} + B_h\big[\,|\Delta y|, |\Delta x|\,\big]\right) v_j
```

*B* is a learned table per head with one number for each row and column distance.
It takes the place of position codes, so the same weights work at every view size.
The middle panel shows the first head of stage 3: it favors cells two or three
steps away in the same row or column, and the cell itself least of all. At
*S* = 640 a stage 3 cell compares with 196 cells instead of 1,600.

The 40 × 40 grid needs 42 × 42 cells to fill its windows. The blank ones act as
keys, as they did in training, but the app computes no answers for them.

Nearly all the arithmetic is matrix multiplication, so one kernel decides the
speed. Weights lie in memory as 4 × 4 blocks. An invocation loads a row of blocks
once and applies it to eight cells, which gives 4 outputs for each. A 4-bit block
is two words, unpacked with `unpack4x8snorm`, and the scale of each output is
multiplied in at the end. Values are 16-bit floats where the GPU has them.

Stage 1 widens 64 channels to 256 on the finest grid. It runs in three strips
with a row of overlap on each side, so that the wide layer never exists at full
size.

A reading takes many frames' worth of GPU time. It is cut into pieces of about
4 ms, with at most two on the GPU at once (eight in a browser), so a canvas frame
waits for no more than those. The size of a piece comes from its multiplications
and a slowness μ learned on the device:

```math
\mu \leftarrow \tfrac{3}{4}\,\mu + \tfrac{1}{4}\,\frac{t_\mathrm{busy}}{t_\mathrm{nominal}}
```

## From a stroke to four guesses

<p align="center"><img src="../assets/engine/object-selection-prompt.svg" width="880" alt="A stroke marks the cells it covers and places five points. A list of tokens and a grid of picture cells read from each other, twice. Four tokens become weights, and each gives one guess: parts of different sizes and the whole."></p>

Segment Anything takes points, boxes and an earlier mask. None of them says which
area was painted. Our decoder gets three inputs:

- **Points** along the path of each stroke, the latest 24 in the view. A stroke of
  length ℓ and radius *r* in a view of side *L* gives
  $`\mathrm{clamp}(\mathrm{round}(\ell / \max(1.5r, L/20)) + 1,\ 2,\ 5)`$.
- **Painted cells** in two planes, one for adding strokes and one for removing
  ones. A cell of the *S*/4 grid counts when over 30% of it is covered, with the
  brush drawn at 0.8 of its radius.
- **The selection so far**, as +8 and −8 per cell.

The two maps go through small convolutions down to *S*/16 and are added to the
picture cells. A point at $`c \in [0,1]^2`$ becomes a token through random Fourier
features and a learned vector for its kind:

```math
z(c) = \big[\sin 2\pi(2c-1)\Gamma,\ \cos 2\pi(2c-1)\Gamma\big] + v_\pm \qquad \Gamma \in \mathbb{R}^{2\times128}\ \text{fixed}
```

One rating token and four guess tokens join the points. In a two-way layer the
tokens attend to each other and read the picture cells, then the picture cells
read the tokens. That second direction tells a cell far from the stroke what was
painted. At the end each guess token $`z_g`$ becomes 32 weights, and a guess is
their product with the enlarged picture:

```math
M_g(y,x) = \psi_g(z_g) \cdot U_4(y,x) \qquad \kappa = \varphi(z_\mathrm{rating})
```

$`M_g > 0`$ means selected, and $`|M_g|`$ how sure. $`\kappa_g`$ is the network's
estimate of how well the guess overlaps the right answer. Four guesses exist
because one stroke can mean a button, the pocket or the coat. The app takes the
one with the highest

```math
\mathrm{score}_g = \kappa_g \cdot \frac{|M_g > 1|}{|M_g > -1|} + \frac{|(M_g>0) \cap A^+|}{|A^+|} - \frac{|(M_g>0) \cap A^-|}{|A^-|}
```

where $`A^+`$ and $`A^-`$ are the painted cells. The fraction beside $`\kappa_g`$
is near 1 when moving the threshold hardly changes the area, and it catches vague
answers that the rating alone lets through.

Only the part of a guess that touches the stroke counts: a flood from the painted
cells through cells the guess wants changed. A stroke on one of two identical
objects leaves the other alone. While a selection began empty and every stroke
added to it, the flood also crosses cells that are already selected, so a dab can
add the rest of an object on both sides. What it reaches only that way counts in
blocks of 2 × 2 cells, so slivers along the old outline stay as they are.

## Choosing where to look

<p align="center"><img src="../assets/engine/object-selection-views.svg" width="880" alt="Squares around a stroke, each half as wide as the last. The whole page shows the object in 26 px cells, a quarter-width square cuts it off, and the last view fits it with 8 px cells."></p>

On a 4,096 px page the whole-page view has 26 px cells. A small object vanishes in
them, and a large one doesn't fit a close view. The app starts with the page at
*S* = 640 and then tries squares of ½, ¼, … of its longer side around the stroke
at *S* = 384. It stops at 160 px or 1.4 times the stroke's extent. Corners snap to
1/16 of the side, so nearby strokes share a kept reading.

An answer that is cut off by its view can't be right however well it is rated. A
view runs out when more than 3% of the answer's outline lies on a side where the
page continues. Answers rank by three keys in order: they change something, they
don't run out, and their score. The search ends early at a score of 1.8. A view
that runs out on one side moves that way and tries again, at most twice.

After the pen lifts, one last view fits the answer and the stroke with a 20%
margin, at up to 768 px, if that is at least 1.4 times finer or the answer is
still cut off. Blocks reached across selected cells count for the fit where every
cell is above 1. Its score gains the
overlap with the answer before, times the square of the share of that answer it can
see, so the close view refines the object already found and doesn't switch to a
part of it.

Squares at least four times their input size sample a half-size copy of the page,
made once per picture, instead of averaging the full page each time.

## From the map to the edge

<p align="center"><img src="../assets/engine/object-selection-edge.svg" width="880" alt="A coarse map with its zero line. Pixels linked to their eight neighbors, with weak links where the color changes and a line cutting through them. The solved line follows the edge of the object, several pixels from the zero line of the map."></p>

The map has one value per 4 input pixels, 8 page pixels in the example above.
Enlarged and cut at zero it gives a smooth line near the edge. Every pixel within
ρ of that line is open again, and the edge is the cheapest boundary through the
open band:

```math
\min_{0 \le u \le 1}\ \sum_{(p,q)} c_{pq}\,|u_p - u_q| \;-\; \sum_p e_p\,u_p
```

*u* is 1 for selected pixels, and pixels outside the band keep their value. The
first sum charges for the boundary, by how alike the pixels are that it separates:

```math
c_{pq} = \lambda_{pq}\left(0.02 + \frac{1}{1 + \lVert\Delta\mathrm{Lab}\rVert^2 / 9^2}\right) \qquad \lambda = 1 \text{ or } 1/\sqrt2 \text{ on diagonals}
```

The second sum holds the evidence for each pixel, from the map and from color:

```math
e_p = 0.075\,\mathrm{clamp}(M_p, \pm 6) + 0.075\,\mathrm{clamp}\!\left(\ln\frac{h_\mathrm{in}(I_p) + \epsilon}{h_\mathrm{out}(I_p) + \epsilon},\ \pm 3\right) \qquad \epsilon = 2 \cdot 10^{-4}
```

$`h_\mathrm{in}`$ and $`h_\mathrm{out}`$ are blurred 16³ color histograms of the
settled pixels on each side, within 4ρ of the band, read at the pixel's color
*I*. Links alone would shorten the
line across any thin part. The evidence holds a strap in place because its color
occurs inside and not outside.

Letting *u* be fractional makes the problem convex without changing its minimum:
this is the continuous form of a graph cut, and cutting *u* at ½ gives a cheapest
boundary. Max-flow algorithms find the same boundary in a number of steps that
depends on the picture. The app uses the Chambolle–Pock primal–dual iteration, in
which each pixel reads only its eight neighbors:

```math
\begin{aligned}
f_{pq} &\leftarrow \mathrm{clamp}\big(f_{pq} + \tau(\bar u_q - \bar u_p),\ \pm c_{pq}\big) \\
u_p' &= \mathrm{clamp}\Big(u_p + \tau\big(e_p + \textstyle\sum_q f_{pq}\big),\ 0,\ 1\Big) \\
\bar u &\leftarrow 2u' - u
\end{aligned}
```

It converges when $`\tau^2 \lVert K \rVert^2 < 1`$, and for differences along
eight neighbors $`\lVert K \rVert^2 = 12`$. The step is therefore
$`\tau = 0.2886 \approx 1/\sqrt{12}`$. An earlier step of 0.35 was past the bound
and left stripes in flat areas, where no link is weak and only the evidence
decides. The number of passes is fixed at 80.

Memory exists only for the 16 × 16 px tiles that the band touches, so the cost
follows the length of the outline. The first solve runs at up to 1,024 px on the
longer side with ρ = *L*/256 + 1. A larger view gets a second solve at full size, in
a band of 1.5 coarse pixels around the first line, with $`e = 0.1(2u - 1)`$. The
painted cells are never open: what the brush covered stays selected.

While the pen is down there is no solve. The canvas draws the map's zero line, with
coverage $`\mathrm{clamp}(\tfrac12 + g/|\nabla g|,\ 0,\ 1)`$ for the interpolated
value *g*.

## Training

<p align="center"><img src="../assets/engine/object-selection-training.svg" width="880" alt="Three teacher answers along a line across an edge, their median, and a trust that drops where they differ. Loss points crowded on an outline and scattered elsewhere. A staircase of sixteen steps that rounds a weight."></p>

The outlines come from a larger network, SAM 2.1, which looks at each object in
several crops. The label is the median of its answers $`\sigma_k`$, and the trust
is their agreement:

```math
t = \mathrm{median}_k\,\sigma_k \qquad w = 1 - (\max_k \sigma_k - \min_k \sigma_k)
```

A second network redraws the edge at full detail in 512 px windows. It runs on the
outline *o* and on its inverse, $`(f(o) - f(1-o))/2`$, which cancels a preference
for growing or shrinking. Where the two networks disagree over an area, *w* = 0.

Every term of the loss is weighted by *w*. For one guess with *p* = σ(*M*):

```math
L_g = 20\,\mathrm{mean}\big(|p-t|^2\,\mathrm{BCE}(p,t)\big) \;+\; 1 - \frac{2\sum pt + 1}{\sum p + \sum t + 1} \;+\; \underset{\mathrm{points}}{\mathrm{mean}}\ \mathrm{BCE}(p,t)
```

The first two terms, focal and Dice, see the *S*/4 grid, where a thin gap hardly
counts. The third samples the enlarged guess at 6,000 points along the true
outline, up to 3,000 of them in gaps, holes and thin parts, plus 2,000 anywhere at
weight 0.4. The guesses share the loss unevenly:

```math
L = \tfrac12 L_0 + \min(L_1, L_2, L_3) + \tfrac14 \sum_g (\kappa_g - Q_g)^2
```

Only the best of the last three learns from an example, so they specialize in
readings of the stroke instead of averaging them. *Q* is the overlap with the
right answer. On a first stroke, parts of the object outside the view count as
missed, which teaches low ratings for views that cut it off.

Strokes are simulated. An example has up to six, and each new one is painted on
the largest remaining mistake of the network's own last answer.

Large layers have 4-bit weights with one scale *s* per output channel. Training
runs with the rounding in place, so the network adapts to it, and the scale is
trained too (learned step size quantization). The gradient of the rounding itself
is taken as 1:

```math
\tilde w = s \cdot \mathrm{round}\big(\mathrm{clamp}(w/s,\ -8,\ 7)\big)
```

*s* starts at the best of 23 clipping points between 45% and 100% of the largest
weight. Layers under 20,000 weights and the two enlargements have 8 bits. Those of
2,000 or less, biases and scales keep 16 or 32.

## The outline map for the lassos

<p align="center"><img src="../assets/engine/object-selection-outlines.svg" width="880" alt="A target peak less than 2 px wide. The cost across one row of a lasso strip: color alone is cheapest at a strong line inside the object, and color with the map is cheapest at the outline."></p>

The Snap of the lassos finds the
[cheapest path along a drawn line](selections.md#snapping-a-line-to-an-edge). By
color alone, a highlight beside an armor plate beats a soft outline. A small part
of the network therefore marks where objects end. It reads the same three encoder
grids and returns a map at full input size, 768 px for what is on screen. The
target at distance *d* from an outline and the loss are

```math
g(d) = e^{-(d/0.8)^2/2} \qquad
L = B_{|d|<1.5} + B_{1.5 \le |d| < 14} + 0.5\,B_\mathrm{inside} + 0.2\,B_\mathrm{outside}
```

*B* is the mean cross-entropy over one band of pixels, and *inside* and *outside*
are those at least 14 px from the outline. Each band has its own mean because
outline pixels are a tiny share of a picture. A mark inside an object is a fold or
a stripe and weighs more than one outside, where other objects have outlines that
this label doesn't show.

In one row of the lasso's strip, let *q* be the map's peak divided by 0.3 and
capped at 1, and *m* the map divided by the average peak of nearby rows. The map
changes the edge strength *s* and the share of it that counts as seen:

```math
s' = s\,(1 - q + q\,m^2) \qquad
\mathrm{seen} = (1 - 0.8q)\,\min(s'/\bar s,\ 1) + 0.8q\,m
```

With *q* = 0 this is the lasso without the map. As *q* rises, lines the map doesn't
mark fade, and marked ones count even where the color barely changes. The charge
for leaving the drawn line grows with *q* as well, from 0.5 to 1 for a freehand
lasso.

The map is made while the canvas rests. It is made again when the picture changes,
when the view shows something it doesn't cover, or when zooming in makes its cells
more than 1.5 times too coarse. A lasso that starts before it is ready follows
color alone.

## Where the code is

| What | Where |
| --- | --- |
| Network layers | [reading.rs](../../crates/layer-render-wgpu/src/object_network/reading.rs), [answer.rs](../../crates/layer-render-wgpu/src/object_network/answer.rs), [weights.rs](../../crates/layer-render-wgpu/src/object_network/weights.rs) |
| Kernels | [core.wgsl](../../crates/layer-render-wgpu/src/object_network/core.wgsl), [windows.wgsl](../../crates/layer-render-wgpu/src/object_network/windows.wgsl) |
| Pacing | [steps.rs](../../crates/layer-render-wgpu/src/object_network/steps.rs) |
| Views and scores | [painted_looks.rs](../../crates/layer-ui/src/painted_looks.rs), [selecting.py](../../tools/selection-model/selecting.py) |
| Edge solver | [snap.rs](../../crates/layer-render-wgpu/src/object_network/snap.rs), [snap_rw.wgsl](../../crates/layer-render-wgpu/src/object_network/snap_rw.wgsl), [edge.py](../../tools/selection-model/edge.py) |
| Lasso cost | [edge_snap.rs](../../crates/layer-engine/src/edge_snap.rs) |
| Training | [model.py](../../tools/selection-model/model.py), [train.py](../../tools/selection-model/train.py), [labels.py](../../tools/selection-model/labels.py), [shrink.py](../../tools/selection-model/shrink.py), [train_outline.py](../../tools/selection-model/train_outline.py) |
