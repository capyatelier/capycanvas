# From pen samples to brush contacts

[Editor internals](README.md)

A stroke has to reach the pen's tip in the frame that handles the newest sample,
and at that moment its last stretch is still undecided. At the default setting,
smoothing averages the last 63 ms of input. Apple Pencil can revise a sample's
pressure after delivering it. A tapered end depends on where the pen lifts. This
page covers how the engine draws the whole line up to the pen and still commits
only contacts that can't change. The short version is in
[From pen to glass](../engineering.md#from-pen-to-glass).

## Committed contacts and the replaceable tail

<p align="center"><img src="../assets/engine/stroke-input-tail.svg" width="880" alt="Two frames of one stroke. Contacts older than 8 ms are committed. A copy of the brush state continues through the newest samples and a forecast. In the next frame the committed part has grown, and the tail follows the real samples instead of the old forecast."></p>

Contacts come out of a sequential generator. Its state holds the distance left to
the next contact, the filtered speed and heading, the smoothing history and the
position in the random sequence. Each frame uses it twice:

```text
commit   G ← G + samples with t ≤ t_newest − 8 ms      paint into the layer
show     G′ = copy(G) + newer samples + forecast       paint as a preview
```

Both sets of contacts leave in the same frame, so a sample is visible in the
first frame that sees it, and its committed contacts follow a frame or two later.
The next frame throws away G′ and everything it painted. G′ inherits the random
sequence, so grain and scatter don't change when a sample moves from the tail to
the committed part.

The 8 ms are measured on the samples' own timestamps. A late or skipped frame
changes when a sample is committed and never what it paints, because G sees the
same samples in the same order. The one exception is an airbrush held still, which
sprays by time. A hold without new samples is timed on the frame clock, and its
duration is recorded with the stroke so that a replay matches. The price of the
scheme is that samples inside the window are painted again every frame.

Stamps that pick up wet paint and simulated watercolor on a paint layer have no
tail and commit every confirmed sample at once. A tail for wet stamps would
need its own copy of the paint on the brush and on the canvas (1.6 to 3 times
the work of the paint it previewed), and simulated watercolor has no preview of
its own.

### Lifting the pen

With smoothing on, the line still trails the pen when it lifts. The remaining
contacts are generated once, at pen-up, by the code that commits a stroke. Over
32 ms they are uncovered along the path with the easing *u*³(10 − 15*u* + 6*u*²),
and the stored contacts are then committed as they are. A new pen-down commits
them immediately.

Drawing a fresh preview over the last one during those 32 ms would be simpler,
but dry contacts combine as *c* + (1 − *c*)*a*, and the overlap visibly darkens
soft edges.

### Samples that change later

Apple Pencil reports pressure and tilt as estimates and sends the measured values
a few milliseconds later, addressed by a token. Until a token resolves, its
sample stays in the tail for up to 50 ms of sample time. The correction replaces
the value in place, using the view and the pressure curve the original sample had.
Once a sample is committed, a later correction for it is dropped, since committed
contacts are never replayed.

If the pen lifts first, the engine waits at most 32 ms. Samples that are still
estimates get a pressure on a straight line in time, from the last measured value
to the value at the lift. Committing estimates as they arrive would save the
placeholder pressure that starts every Pencil stroke, and the line would begin
thin.

## Smoothing as an exact convolution

<p align="center"><img src="../assets/engine/stroke-input-smoothing.svg" width="880" alt="Left, jittered samples and the smooth curve through them. The curve ends behind the newest sample, and a dotted continuation reaches it. Right, the kernel 20u(1 − u)³ over one unit of clock time, spanning two blocks of stored moments."></p>

The samples define a piecewise linear path *q*, which carries x, y and pressure.
The smoothed stroke is its convolution with a one-sided polynomial kernel:

```text
h(u) = 20 u (1 − u)³          0 ≤ u ≤ 1
y(t) = ∫₀¹ h(u) q(z(t) − u) du
dz/dt = 1/H
```

The weights are positive, so the curve can't overshoot the input's convex hull.
The result has continuous curvature at any sample rate, and it can be evaluated
between samples. A brush that sweeps along a 60 Hz path draws a curve through it
instead of chords.

Pressure goes through the same kernel. If the path were delayed and the pressure
weren't, width changes would land early on the line and a lift would end blunt.
The pressure of the pen-up event itself is ignored, because pens report either
zero or a repeat of the last move there.

**Strength.** The slider sets the time constant *τ* = strength × 200 ms of an
exponential smoother. *H* is then chosen so that both let the same share of
independent sample noise through at the measured report interval Δ:

```text
Σ wᵢ(H)² = tanh(Δ / 2τ)       H → (200/63) τ  as Δ → 0
```

*wᵢ* are the weights the kernel puts on each sample. Beyond four intervals their
sum of squares is a polynomial in Δ/*H*, so each of the 28 bisection steps that
solve for *H* costs the same however long the window is. Strength 10, the
default, gives *H* = 63 ms at 240 Hz. The mean age of the kernel is *H*/3, so the
smoothed line runs 21 ms behind the pen. The report interval drifts, and *H* with
it; the clock rate 1/*H* is eased between samples with a smoothstep, which keeps
curvature continuous across the change.

**Evaluation.** At full strength the kernel covers 0.63 s of samples, and one
frame evaluates the curve at many points. Expanding *h* turns the integral into
five moments of the input:

```text
Mⱼ(z) = ∫ q(s) sʲ ds          j = 0…4
```

Each sample stores the running moments, and a window is a difference between
them at its two ends. Over a long stroke that difference would lose its
precision, so the sums restart at every whole unit of *z*, relative to a local
origin. A window is one unit long and touches at most two of these blocks.

The curve is split between samples until a chord is within *ε* = 0.05 screen
pixels of it. With *A* a bound on the curve's acceleration over the interval, the
test is *A*Δ*t*² ≤ 8*ε*. The bound adds up the change in slope at each sample
times the kernel's maximum over the interval, with a term for the changing clock.
It needs no evaluation of the curve.

The tail uses the same convolution. A copy of the model takes the forecast as
further samples, so the preview leaves the committed line with the same position,
tangent and curvature. Up to strength 10 the whole forecast is shown. Above it,
the forecast is shortened as the smoothing delay grows.

## Filters of imported brushes

<p align="center"><img src="../assets/engine/stroke-input-ordered.svg" width="880" alt="Left, two centered kernels, a short one and a longer one with side lobes. Middle, samples reflected through the end point, where the smoothed line still ends. Right, whole-pixel samples and the line fitted through them."></p>

Some brush files carry settings for input filters of their own. Such a brush runs
its samples through these four stages, in this order, instead of the convolution
above.

**Motion** resamples the input at 240 Hz for a pen and 120 Hz for a finger or mouse,
then applies a windowed sinc. With *R* that rate, *m* the amount and *e* the
expression setting:

```text
f  = R(1 − m^0.01) + m^0.01/16  Hz                cutoff
hᵢ = sinc(2f(i + 1 − L/2)/R) · blackmanHarris(i/L)      L = (R/f)(1 + 7e)
k  = F⁻¹(|F(h)|) / Σ                              at most 1,024 taps
```

Taking the magnitude of the spectrum removes the phase, so the kernel is centered and
doesn't shift the line along the stroke. A higher *e* gives a longer window and a
steeper cutoff, which keeps more of the gesture at the same cutoff.

**Streamline** eases position and pressure toward each sample:

```text
x ← x + (sample − x)·(1 − r^(R·Δt))      r = 0.96 s^(1/8)     position
                                         r = 0.999 p^(1/16)   pressure
```

The small exponents put most of a slider's effect near its low end. A queue holds
back the newest 50 ms. When the stroke ends, the easing over those samples rises
toward 1, and the line arrives at the pen.

**Stabilization** is a centered mean of 2*h* + 1 samples, *h* = ⌊120·*a*^2.2⌋ for the
amount *a*.

A centered filter needs samples past both ends of the stroke. They are made by point
reflection, *x*(*n* + *i*) = 2*x*(*n*) − *x*(*n* − *i*). Every pair then averages to the
end point, so the smoothed line starts and ends exactly at the pen. Repeating the last
sample instead would pull the end back into the stroke.

**Pixel steps** come last. A mouse reports whole pixels, and a slow diagonal becomes a
staircase that the stages above follow when they are set low. Within 12 screen pixels
of a point, a quadratic in arc length is fitted to the path with triangular weights,
and the point moves to its value there. The move is limited to what rounding can cause:
half a pixel across the path and √½ along it. It fades out as samples get 2 to 4 px
apart.

A centered filter needs samples that haven't arrived, so the preview runs the same
stages on a copy, adds the forecast and drains them. The queues store full blocks of 64
samples behind shared pointers, which makes the copy independent of the stroke's
length.

## A forecast with an error budget

<p align="center"><img src="../assets/engine/stroke-input-prediction.svg" width="880" alt="Left, samples of a pen that has started to turn. A 128 ms fit misses them, and a 64 ms fit follows them and continues ahead of the pen inside a widening band. Right, the standard deviation of the forecast grows with time and is cut where it crosses the budget."></p>

A pen moving at 2,000 px/s is 32 px past a sample taken 16 ms before the frame
appears. The engine covers that distance with a motion model of constant turn
rate and tangential acceleration:

```text
v(t) = max(v₀ + a t, 0)       θ(t) = θ₀ + ω t       ẋ = v (cos θ, sin θ)
```

Lines, arcs and a pen braking to a stop are all solutions of it. The six
parameters are fitted by Levenberg–Marquardt, in at most 12 iterations, with
weights that decay over 48 ms. The fit is to the positions themselves, because
velocities taken from differences of samples are too noisy.

**How much history.** The fit is repeated over nested windows, from 128 ms down
to four samples, halving each time. A shorter window replaces a longer one only
when it lowers the squared error on its own samples by more than 22.46 *r*², the
99.9% point of *χ*² with six degrees of freedom. A window whose best fit leaves
more error than *r*² can explain is skipped. *r*² is the measured noise, plus
the noise of the clock: a timestamp rounded to *δ* moves a sample by up to *vδ*,
which adds (*vδ*)²/12. At 2,000 px/s and whole milliseconds that is 0.58 px rms,
twice the 0.3 px assumed for the sensor until there are enough samples to measure
it.

**How far ahead.** The parameters' covariance gives the standard deviation of
the forecast position at every future time. The forecast ends where

```text
σ(t) > √(2² + 9.21 r²)  px
```

It is also bounded to 96 px of travel beyond the frame's own time, and it is zero
below 12 px/s. A pen that brakes stops where the chosen fit says it will. A
shorter window can move that stop closer only if every window from the chosen one
down shows a deceleration of more than two standard deviations. The same
two-sigma test on the newest three reports alone fires on about 2% of the frames
of steady motion, and each false alarm pulls the tip back for one frame.

A shorter horizon applies at once. A longer one is approached by 1 − e^(−Δ*t*/*T*) per
sample, *T* being the look-ahead asked for, so the tip doesn't jump out again after a
turn.

**What is drawn.** Inside that horizon the path comes from a quadratic fitted to
the last 40 ms, and it looks about 0.36 rad into a turn at most. To keep the tail
from swimming, the previous forecast is carried over and blended in by future
time: the old guess for an instant is mixed with the new guess for the same
instant, by at most 8 px and with a 20 ms memory. Averaging the two endpoints
would mix two different instants and add lag. A drop to 65% of the speed, or a
turn of 0.22 rad, between consecutive 8 ms chords discards the memory at once.

Where the platform supplies predicted samples, they replace this path. The fitted
model still bounds their length, and continues them if they end before the
frame's display time. Mice get no forecast, and neither do tablets that the
platform reports as having no screen.

The tail of a swept brush narrows to 75% of its width at the tip and ends with an
extra contact exactly there. Predicted samples live in their own list, which is
cleared by the next real sample and never copied into the stroke.

## When a frame starts

<p align="center"><img src="../assets/engine/stroke-input-frames.svg" width="880" alt="Pen samples above three rows of frames, with dashed lines at each display refresh. Paced frames start a learned lead before the refresh. Display update frames start right after the previous refresh. On arrival frames start at each sample and show without waiting."></p>

A frame that starts right after a refresh and finishes in 2 ms waits out the rest
of the 8.3 ms, and the samples that arrive meanwhile miss it. When a stroke's
frame starts depends on how the platform delivers input and shows frames.

**Paced**, on Linux, Windows and macOS. The frame starts as late as it can and
still make the refresh. Strokes learn their own lead, apart from other frames:

```text
lead = work + margin          in steps of period/32
```

*Work* is the second slowest time from start to GPU completion in the last 128
frames. The compositor's deadline isn't known, so *margin* is searched for: it
lies halfway between the smallest slack that made its refresh and the largest that
missed.

**At the display update**, on iPad. UIKit hands over each update's touches in one
batch at the start of the update, so waiting would gain nothing and miss the
composite. Fresh input renders once per update, with at most one earlier ink
frame still waiting to be shown.

**On arrival**, on Android with a shared presentable image. There is no refresh to
aim for, and each batch of input renders as it comes.

In a browser, frames run in the browser's own animation callback.

The first sample of a stroke and the pen-up skip the schedule. A frame drains the
whole input queue, up to 4,096 events. Platform predictions are read at the time
the frame should appear: the refresh it aims for, plus the median of the last 15
measured delays between that refresh and the actual display. The engine's own
forecast aims 16 ms past the start of the frame by default.

To measure latency, a frame can carry the timestamp of the newest sample whose
contacts it paints. A sample still waiting for its pressure doesn't count as
painted.

## Spacing and tapers

<p align="center"><img src="../assets/engine/stroke-input-spacing.svg" width="880" alt="Left, equally spaced contacts along a path with corners at the samples. The distance left at one sample carries into the next segment. Right, a tapered line whose end is held back, and the taper profile at pointiness 0, 0.5 and 1."></p>

A brush that lays separate stamps walks the path by arc length. The distance to
the next stamp is evaluated from the stamp just placed, so it follows pressure:

```text
d = max(2r · spacing + offset, ¼ px)
```

What is left of *d* at a sample carries into the next segment. Splitting the same
path into more samples doesn't move a stamp.

Scatter then moves each stamp off the path by up to *A* along it and *B* across it.
*U₁* and *U₂* are hashes of the stamp, uniform from 0 to 1, *V₁* and *V₂* the same
from −1 to 1, and *b* is the bias from −1 to 1:

```text
round    ρ = U₁^(½·4ᵇ)                        offset = ρ·(A cos 2πU₂, B sin 2πU₂)
axes     offset = (A·sign(V₁)|V₁|^(2ᵇ), B·sign(V₂)|V₂|^(2ᵇ))
```

At *b* = 0 both fill their area evenly: the square root in the first makes up for the
rings of a disk growing with their radius. A positive bias gathers the stamps on the
path, a negative one toward the edge.

A brush that sweeps one contact along the path needs vertices instead, and only
where the line bends or the pen's pose changes. Skipped samples aren't kept to
test against. If the path from the last vertex has length *L* and its chord is
*c*, every skipped sample lies in the ellipse with the two ends as foci and *L*
as its major axis, and the error is at most half the minor axis:

```text
error ≤ ½ √(L² − c²)
```

Without smoothing, a vertex is placed when that exceeds 1% of the contact's radius
or ¼ px, whichever is larger. Smoothing tightens the ¼ px to 0.05 screen pixels. A
pressure change that moves the edge by more than the first limit places a vertex
too, as does 0.04 rad of tilt or twist.

### Tapers that end at an unknown point

A taper narrows the line by its distance from the ends, and the far end isn't
known until the lift. With *u* running from 0 at the tip to 1 at the inner end of
the zone:

```text
width(u) = W (1 − (1 − u)²)ᵉ          e from 0.12, blunt, to 1, pointed
```

*W* is the width at the highest pressure so far: since the start of the stroke for
the first taper, and since the start of the zone for the last one. A light
touch-down or a fading lift would otherwise narrow the line a second time. Over
the inner half of the zone the outline blends into the width the pen's pressure
gives, which can't fall below its value where the end zone begins.

Contacts closer to the pen than the end zone are held back. Each frame shows them
shaped as if the pen lifted now, and commits those the zone has moved past. The
highest pressure is a range maximum over the held contacts, kept in a sparse table
of power-of-two spans, so each lookup compares two entries.

A long zone on a large brush would hold unbounded work. At 16,384 contacts, 4 MiB
or 256 covered tiles (more for very wide tips), the zone stops growing with the
stroke and the oldest contacts are committed.

## Moving views and near-upright pens

Samples arrive in physical screen pixels. The view can move between the time a
sample is queued and the frame that reads it, so each one names the revision of
the view it was drawn in. The engine keeps the last 16 view transforms, and drops
the oldest only when the input queue is empty.

The direction of tilt loses meaning as the pen approaches upright: a small jitter
in tilt becomes a large swing in heading. The direction is low-pass filtered with
a time constant that grows as the lean *φ* shrinks, and the lean itself passes
through unfiltered:

```text
follow = 1 − exp(−Δt · min(φ/15°, 1) / 40 ms)
```

## Where the code is

| Part | File |
| --- | --- |
| Sample records and contact checks | [content-input](../../crates/content-input/src/lib.rs) |
| Input queue, tilt and view mapping | [input.rs](../../crates/layer-engine/src/input.rs) |
| Committing, previews and pen-up | [canvas.rs](../../crates/layer-engine/src/canvas.rs) |
| Late sensor values | [corrections.rs](../../crates/layer-engine/src/corrections.rs) |
| Smoothing | [curve.rs](../../crates/layer-engine/src/brush/smoothing/curve.rs), [preview.rs](../../crates/layer-engine/src/brush/smoothing/preview.rs) |
| Filters of imported brushes | [ordered_filter.rs](../../crates/layer-engine/src/brush/ordered_filter.rs), [brush_options.rs](../../crates/layer-core/src/brush_options.rs) |
| Prediction | [feedback.rs](../../crates/layer-engine/src/feedback.rs), [motion_fit.rs](../../crates/layer-engine/src/feedback/motion_fit.rs), [local_motion.rs](../../crates/layer-engine/src/feedback/local_motion.rs), [output.rs](../../crates/layer-engine/src/feedback/output.rs) |
| Contact spacing | [brush.rs](../../crates/layer-engine/src/brush.rs) |
| Tapers | [taper.rs](../../crates/layer-engine/src/brush/taper.rs) |
| Frame start | [pacing.rs](../../crates/layer-canvas-host/src/pacing.rs), [frame_clock.rs](../../crates/layer-canvas-host/src/frame_clock.rs) |
