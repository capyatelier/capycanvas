# Rulers and symmetry

[Editor internals](README.md)

A ruler changes where the samples of a stroke land. Symmetry repeats the
contacts the brush makes from them. One acts before the brush runs, the other
after it.

## Choosing a line

<p align="center"><img src="../assets/engine/rulers-choice.svg" width="880" alt="A pen path starts toward one line of a perspective guide and then follows another. When it is closer to the second line by more than 6 px, the stroke moves there. A chart shows its distance from both lines."></p>

A straight ruler or an ellipse takes a stroke that starts within 12 screen
pixels of it, the nearest one first. Otherwise the stroke belongs to the one
page-wide guide in use: parallel, radial, concentric rings or perspective.

A perspective guide offers up to six directions through any point, three of its
own and three to vanishing points the artist adds. Until the pen has moved 6 px,
every sample lands on the start point. The stroke then takes the line closest to
the pen. One pixel of wobble at 6 px turns the pen's heading by 9°, so this
first choice can be wrong.

It stays open until the pen turns back or is 160 px from the start. If another
line becomes closer than the current one by more than 6 px, the stroke is
canceled and its recorded samples are replayed along that line. The test
compares distances rather than angles, so the evidence grows with the length of
the stroke, and the margin keeps a pen between two lines from switching back and
forth.

### A projection inside the input transform

A chosen line has an origin *o* and a unit direction *d*. Input already maps
surface pixels to the document with a matrix *M* and an offset *t*. The ruler
replaces them, sample by sample:

```text
M′ = d·dᵀ·M          t′ = o + d·dᵀ·(t − o)
```

Predicted samples go through the same matrix, and a late correction reuses the
one stored with its sample. Pressure and time are untouched. Speed and distance
are measured between projected points, so drifting away from the line adds
nothing to either. Smoothing can run afterward, since an average of points on a
line is on the line.

### At a vanishing point

The direction toward a vanishing point is undefined at the point itself. When
the pen starts within one document pixel of it, candidates are scored by the
sine of their angle to the pen's heading, and the heading itself joins them with
a fixed score of 0.26. A real direction wins within 15° of the movement.
Otherwise the stroke leaves as a ray in the direction the pen took. A radial
ruler does the same within 6 screen pixels of its center, where a tiny offset
would otherwise set the angle.

## Curved guides

<p align="center"><img src="../assets/engine/rulers-curves.svg" width="880" alt="A pen drifts across a thin ellipse. The nearest point jumps to the far side, but the stroke stays on the side it started on. Rings around an off-center hub, and straight lines bent inside a circle by a fisheye."></p>

No matrix projects onto an ellipse. The ruler stores a parameter *t* instead and
moves it to follow the pen. Taking the nearest point on the whole curve would
make the stroke jump across a thin ellipse as soon as the hand passed the
middle. The search therefore starts from the last *t* and walks downhill in
squared distance, doubling its step from 10⁻⁴ up to 0.05 radians until the
distance rises. Golden-section search narrows the bracket. *t* is never wrapped,
so a stroke can go around as many times as the hand does.

Fast samples can be far apart, and a straight chord between them would cut the
curve. Points are inserted between two samples until no chord strays more than
*ε* = 0.1 screen pixels:

```text
n = ⌈ |t₁ − t₀| · √( K / 8ε ) ⌉        K ≥ max |c″(t)|
```

On a circle of 400 px radius that is one point every 18 px. Pressure, tilt and
time are interpolated for each. A late pressure correction updates the inserted
points on both sides of its sample and moves none of them. Position smoothing,
which would pull the points inside the arc, is off here.

### Rings in perspective

Concentric circles on a wall are ellipses with different centers. The guide is
one ellipse and its hub, the point where the circle's center appears. In the
coordinates where that ellipse is the unit circle and the hub lies at distance
*s* along the first axis, a point (*u*, *v*) of the wall appears at

```text
x = (u + s) / (1 + s·u)        y = √(1 − s²)·v / (1 + s·u)
```

This projective map keeps the unit circle and moves its center to *s*, so the
camera never has to be known. The inverse gives the radius *r* of the ring under
the pen, and that ring is again an ellipse:

```text
center   s(1 − r²) / k         semi-axes   r(1 − s²)/k ,  r·√((1 − s²)/k)
k = 1 − r²s²
```

As *rs* approaches 1 the ring reaches the horizon and stops being an ellipse, so
rings end at *rs* = 0.995.

### Fisheye

A perspective guide can bend its lines the way an equidistant fisheye lens does.
A point at distance *r* from the lens center moves to *f*·atan(*r*/*f*). A
straight line and the eye span a plane, and that plane cuts the unit sphere
around the eye in a great circle:

```text
p(t) = c·cos t + e·sin t
```

*c* points to the spot on the line closest to the lens center and *e* runs along
the line. The bent line is this circle with each angle from the axis multiplied
by *f*. It has one parameter like the ellipse, so the search and the insertion
rule above work on both.

## Symmetry

<p align="center"><img src="../assets/engine/rulers-symmetry.svg" width="880" alt="One stroke in section 0 appears in seven more sections, every second one mirrored. In the list of contacts, the eight copies of each are next to each other. Across an axis, the strongest copy sets the paint, while adding the copies would leave a dark ridge."></p>

A symmetry guide has a center, an axis at angle *θ* and *n* = 2 to 16 sections.
Copy *k* is a rotation by *kτ*/*n*. In mirror mode *n* is even, and every odd
copy is a reflection:

```text
rotation     | cos φ  −sin φ |     φ = kτ/n
             | sin φ   cos φ |

reflection   | cos φ   sin φ |     φ = 2θ + (k + 1)τ/n
             | sin φ  −cos φ |
```

Smoothing, spacing, taper, prediction and random jitter run once and produce one
list of contacts for the frame. Each contact is then expanded into *n*
neighboring records that share its jitter. The renderer has *n* times the
records to paint.

Each record gets its own center, travel direction and tip rotation. A mirrored
copy also flips the tip image across its second axis, and grain that moves with
the tip turns with it. Paper grain stays fixed to the canvas, so two copies of a
pencil line catch different paper.

### Where copies meet

Two copies of a stroke along an axis cover the same pixels at the same time, and
normal buildup would leave a dark ridge there. One contact and its copies must
deposit what a single contact would. Because the copies are neighbors in the
list, a kernel can settle them as a group before the next contact:

| Engine | Where several copies reach a pixel |
| --- | --- |
| [Stamps](stamps.md#buildup-rules-and-stamp-order) | The one that raises coverage the most |
| Wet stamps, dry media, blenders | The one with the most contact, ties going to the nearer center |
| Dry media on a mask | All, each weighted by a share |
| Watercolor | All, with water and pigment divided by a share |
| Liquify | The mean displacement, weighted by brush strength |
| Rectangles, ellipses | The highest coverage |

The shares are a softmax with a sharpness of 64:

```text
wₖ = e^(64·sₖ) / Σⱼ e^(64·sⱼ)          mask:  αₖ = 1 − (1 − aₖ)^wₖ
```

On a mask *s* is the strength of each copy. The shares add up to 1, so *n* equal
copies compose to exactly the opacity *a* of one. In watercolor *s* is minus the
distance from the tip's center, in units where the tip's edge is at 1. A lead of
1/64 gives one of two copies 73% of the water, so the handover takes a few
percent of the tip's size.

For Liquify, taking the strongest copy would make the displacement jump at the
axis, where two opposite pushes meet. The weighted mean cancels the part that
crosses the axis and keeps the part along it.

### On a vector layer

Each copy is a path. Translucent copies that overlap would darken there, so they
are joined into one path with a nonzero fill. The copies form a group: *a*
overlaps *b* exactly when the original overlaps the copy *a*⁻¹*b*. All pairs
follow from *n* overlap tests.

## A grid on a face

<p align="center"><img src="../assets/engine/rulers-grid.svg" width="880" alt="Two vanishing points seen from the eye at a right angle, which gives the eye's distance. A floor grid in which each line ends where the next would be closer than 4 px."></p>

Directions alone don't say how fast squares shrink with distance. That needs the
camera. Two vanishing points of perpendicular directions are 90° apart seen from
the eye, so the eye lies on the circle that has them as a diameter:

```text
d² = (m − l)(r − m)
```

*l* and *r* are positions on the horizon and *m* is the guide's middle. With a
third point at height *u*, the center of the picture moves off the horizon to
the orthocenter of the triangle of vanishing points, at *v* = *d*²/*u*, and the
focal length becomes √(*d*² − *v*²). With fewer than two points on the horizon
nothing fixes *d*. The guide stores it, starting from 1.5 page widths.

A face is a homography *H* whose columns are its two axes and the corner of the
grid. With the picture centered at *c* and a focal length *f*, the axis toward a
vanishing point (*x*, *y*) is

```text
( x, y, 1 ) / √( (x − cₓ)² + (y − c_y)² + f² )
```

The divisor is the distance from the eye to the vanishing point. It gives both
axes the same real length, which makes the squares square.

### Where lines end

Toward the horizon infinitely many lines crowd together. Let *a* and *w* be the
first and third rows of *H*⁻¹. A page point *q* has the flat coordinate *a*·*q*
/ *w*·*q*. At line *k* of a grid with squares of size *σ*, the distance to the
next line is, to first order,

```text
gap = σ · (w·q) / | a − kσ·w |        (the norm of the x and y parts)
```

Along one line the denominator is constant and *w*·*q* is linear. The point
where the gap falls below 4 screen pixels takes one division to find, and the
line ends there. Snapping applies the same test, so a stroke never follows a
line that isn't shown.

## Drawing the guides

Guides are drawn in the pass that presents the window, on top of the picture.
The CPU clips each line to the page and cuts curves into chords within a quarter
pixel. One instanced draw of quads antialiases every segment from its distance
to the pixel. A segment is 28 bytes, seven `f32` values. Color and opacity take
6 bits per channel and share one of them, which holds 24-bit integers exactly.

When segments change, the old and new lists are compared from both ends, and
only the bounds of what differs in the middle are redrawn.

## Where the code is

| Part | File |
| --- | --- |
| Rulers, curves, perspective, grid | [rulers.rs](../../crates/layer-core/src/rulers.rs) |
| Changing the line during a stroke | [ruler_choosing.rs](../../crates/layer-ui/src/ruler_choosing.rs) |
| Inserted points and corrections | [input.rs](../../crates/layer-engine/src/input.rs) |
| Copies as matrices | [layer-core/src/symmetry.rs](../../crates/layer-core/src/symmetry.rs) |
| Placing contacts | [layer-engine/src/symmetry.rs](../../crates/layer-engine/src/symmetry.rs) |
| Copies in shaders | [symmetry.wgsl](../../crates/layer-render-wgpu/src/symmetry.wgsl) |
| Vector copies | [figures.rs](../../crates/layer-ui/src/figures.rs) |
| Guide lines on screen | [present.wgsl](../../crates/layer-render-wgpu/src/present.wgsl) |
