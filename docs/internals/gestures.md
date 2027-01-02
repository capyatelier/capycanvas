# Touch gestures and moving the view

[Editor internals](README.md)

A finger that lands on the canvas may be starting a stroke, or it may be the
first of two that are about to zoom. Its first event looks the same in both
cases, and the second finger can be up to 500 ms behind. This page covers how
strokes and gestures are told apart, how the view follows two fingers, and how a
resting palm is ignored. What each gesture does is in
[Settings](../ui/settings.md#touch-gestures-and-pen-buttons).

## Strokes, taps and gestures

<p align="center"><img src="../assets/engine/gestures-chord.svg" width="880" alt="Finger contacts over 700 ms. A second finger after 500 ms is ignored and the stroke goes on. One at 180 ms withdraws the stroke, and both move the view. A two-finger tap undoes when its last finger lifts, even if the next tap has landed."></p>

Holding a stroke back until the 500 ms have passed would put half a second
between the finger and its line. A drawing finger paints from its first event
instead, and we keep what is needed to take the stroke back: the camera, the
tool and any open path as they were when the finger landed.

If a second finger lands within 500 ms, the stroke is withdrawn. The engine
drops its dabs and journal entries, and nothing is added to the history. The
recognizer has followed the first finger all along, and goes on as if it had
never painted. After 500 ms the stroke is kept, and a second finger is ignored
until it lifts. Times come from the touch events themselves, so a busy interface
thread doesn't change the outcome.

### Taps

Distances are measured in touch slop, the movement a platform still counts as
holding still. We use the system's value where there is one and 8 pt otherwise.

A tap is decided when the last of its fingers lifts. With *n* fingers, up to
four, it counts if no finger was ever *n* × slop or more from where it landed
and the whole tap took at most 500 ms. Panning starts at one slop, so a tap can
move the view slightly before it is recognized. The view is put back before the
tap's action runs. Ruling out a tap as soon as panning starts would halve its
tolerance when the whole hand slides.

In a row of fast taps, the next finger often lands about 15 ms before the
previous tap's last finger lifts. Once the fingers of a possible tap begin to
lift, a new contact starts a gesture of its own. The first tap still counts if
its last finger leaves in place and in time.

A gesture that reaches three fingers before the view has moved never moves it,
even when it is back to two fingers. If two fingers have already started, a
third that lands within 200 ms of the second cancels the movement and restores
the view, unless the first two are moving in opposite directions, as they do in
a pinch.

## Two fingers move the view

<p align="center"><img src="../assets/engine/gestures-transform.svg" width="880" alt="Two contacts on a grid, before and after it is enlarged and turned, on the same grid points. Next to it, the turn of the view against the turn of the fingers: flat up to 3 degrees, then meeting the diagonal at 10 degrees."></p>

Two contacts that move from *a*₀, *a*₁ to *b*₀, *b*₁ fix exactly one combination
of pan, zoom and rotation. We take it from the midpoints and the half vectors
between the fingers:

```text
p = (a₀ + a₁)/2     u = a₁ − p
q = (b₀ + b₁)/2     v = b₁ − q
s = |v| / |u|       θ = atan2(u × v, u · v)
t′ = q + s·R(θ)(t − p)
```

*t* is the camera's translation, *s* multiplies its zoom, and θ is added to its
angle. Each touch event applies one such step. The steps multiply out to the
transform from the first position to the last, so the canvas points under the
fingers stay there however the platform batches its events.

The gesture starts when the pan |*q* − *p*|, the zoom |1 − *s*|·|*u*| or the
turn |θ|·|*u*| adds up to more than one slop. Multiplying by |*u*| turns all
three into a distance at the fingertip, so one threshold works for fingers close
together and far apart. The first step includes everything since the fingers
landed. With only the event that crosses the threshold, a spread from 150 to
300 pt would zoom 1.85 times instead of 2.

With more than two fingers down, the two that landed first drive the view. An
average of all of them would let every extra finger steer. When a finger lands
or lifts, the sums start again from the current positions, and the next finger
can take over without a jump.

### Snapping to a level canvas

Within 3° of a quarter turn the canvas is held level, and from 10° it follows
the fingers exactly. If the fingers are a distance *d* from the quarter turn,
with *h* = 3° and *R* = 10°, the view is *f*(*d*) from it:

```text
f(d) = 0                              d ≤ h
f(d) = t²((2R + h) − (R + h)t)        t = (d − h)/(R − h)
f(d) = d                              d ≥ R
```

The cubic has slope 0 at *h* and slope 1 at *R*, which avoids a jolt at either
end. In between, the canvas turns up to 1.9 times as fast as the fingers. We add
up their angle and apply *f* to the sum, so turning back retraces the same
angles. A gesture that starts inside the range finds its starting angle by
inverting *f* with 32 bisection steps.

### Limits

At least 64 logical pixels of the canvas stay inside the work area. Zoom ranges
from 1% to the point where 16 canvas pixels fill the shorter side of the work
area, or 1600% if that is more. The gesture itself ignores these limits. It
moves a free camera, and we show the nearest allowed one, so fingers that cross
a limit and come back find the canvas where they left it. The next gesture
starts from the view on screen.

For the 64 pixels we inset the work area by that amount and test it against the
rotated canvas on the axes of both rectangles. If they are apart, the canvas
moves by the shortest vector from a corner of one to the nearest point of the
other.

How the artwork stays sharp while the view moves is in
[Building the engine](../engineering.md#compose-at-the-resolution-on-screen).

## Pen and palm

<p align="center"><img src="../assets/engine/gestures-palm.svg" width="880" alt="Three windows with a pen tip and a sector where contacts are ignored: to the lower right for a right hand, to the left for a left hand, and below the pen when the hand is unknown."></p>

The hand that holds the pen rests on the screen, often before the tip touches.
Ignoring all touches while a pen hovers would also stop the other hand from
changing the brush size. We ignore only a sector around the tip, where the palm
can be:

| Hand | Sector, counterclockwise from the right |
| --- | --- |
| Right | 270° to 30° |
| Left | 100° to 270° |
| Unknown | 210° to 330° |

Unless the hand is set in Settings, it is read from the pen: a sideways tilt of
more than 10° says which side the hand is on. The radius is 120 mm or 40% of the
window's shorter side, whichever is less.

In Auto, each stroke keeps the last hand indicated by a clear tilt. The
first hover inherits that hand only if its device, contact, tool and time
match the lift. Leaving range clears the hand. A new stroke uses its own tilt.

While the pen hovers, contacts that land in the sector are ignored and fingers
elsewhere work. While it touches, only fingers on [live adjustments](../ui/drag-and-reorder.md#contact-matrix)
outside the sector can start a drag. A contact caught
in the sector stays ignored until it lifts, and keeps the sector in place if the
pen leaves first. Fingers work as soon as the hand is gone, with no timer.

A palm that lands before the pen is in range counts as a finger, and may have
painted or moved the view by the time the pen arrives. Its contact is then
canceled. That withdraws the stroke, as a second finger would, and puts the view
back if only palms had moved it. Fingers moving the view outside the sector stop when the pen
touches down, but the view stays where they put it. Palms detected by the
operating system also reach us as canceled contacts and are undone in the same
way.

The cost is that a finger placed in the sector on purpose does nothing while the
pen is near.

## Quick pinch

<p align="center"><img src="../assets/engine/gestures-flight.svg" width="880" alt="The camera seen from the side, backing away from the canvas along a straight line until all of it is visible. Dots mark equal steps in time. Next to it, zoom rises quickly and levels off while the turn starts slowly."></p>

A fast pinch in fits the canvas to the window at the nearest quarter turn, and a
fast pinch out returns to the view before the fit. The fingers must lift within
300 ms of landing, after changing their distance by a quarter inward or a third
outward. They rarely lift together, and in a fast pinch the last one can still
be moving at 1000 pt/s. So the pair is measured when the first finger lifts, and
the other has 100 ms to follow.

A fit can change zoom, position and angle by a lot at once. We animate it as a
camera above the canvas at height *z* = 1/zoom:

```text
z = z₀ (z₁/z₀)^e        e = eased time
k = (z − z₀)/(z₁ − z₀)
document point = lerp(D₀, D₁, k)
screen point   = lerp(S₀, S₁, k·z₁/z)
```

*D* is the center of the visible part of the drawing and *S* is where it appears
on screen. The camera sits at *D* − *z*·*S*, which these weights make linear in
*k*. Without a turn, it flies along a straight line in (*x*, *y*, *z*) while
equal steps of *e* change the zoom by equal ratios.

The flight takes 100 to 400 ms, set by the largest of the three changes: a zoom
of 2.5 times, a pan of a third of the window or a turn of 30° each count as a
full one. Most of the turn comes late in a fit and early on the way back.

## Gliding after a trackpad swipe

After a swipe on a trackpad the canvas glides on, while fingers on the screen
leave it where they lift. Some platforms send momentum events of their own, and
some browsers send them without saying so. A second glide on top would move the
canvas too far.

Labeled momentum is followed as sent. For the rest we look at the last 12
events, with speeds taken over spans of four. If no speed is more than 4% above
the one before and the last is at least 15% below the first, the platform is
already slowing the swipe down and the app adds nothing. A stream without an end
event counts as finished after 40 ms of silence.

The release velocity comes from the last 100 ms of movement. A parabola fitted
to those positions fails when the fingers slow down before they lift: it peaks
early, and its slope at the end points backward. We treat the canvas as a unit
mass instead and add up the work that each segment, with velocity *v*ᵢ, does on
it:

```text
W ← W + (vᵢ − v(W))·|vᵢ|        v(W) = sign(W)·√(2|W|)
```

The energy of the first segment is halved. Movement in one direction always
gives a velocity in that direction. The glide follows the
[fling curve](../ui/toolkit.md#motion-without-layout) of the interface and
slides along the limit of the view without a bounce. Any touch, click or key
stops it before the event is handled, so a stroke never starts on a moving
canvas.

## Where the code is

| Part | Code |
| --- | --- |
| Recognizing taps, holds and transforms | [`contact-gestures`](../../crates/contact-gestures/src/lib.rs), [`motion.rs`](../../crates/contact-gestures/src/motion.rs) |
| Finger strokes, actions of gestures | [`finger_input.rs`](../../crates/layer-ui/src/finger_input.rs), [`gesture_input.rs`](../../crates/layer-ui/src/gesture_input.rs) |
| Camera, limits, quick pinch | [`camera.rs`](../../crates/layer-ui/src/camera.rs), [`navigation.rs`](../../crates/layer-ui/src/navigation.rs) |
| Rotation snapping | [`rotation_snap.rs`](../../crates/layer-core/src/rotation_snap.rs) |
| Palm zone | [`dispatch.rs`](../../crates/ctk/src/dispatch.rs), [`router.rs`](../../crates/ctk-runtime/src/router.rs) |
| Trackpad swipes and glide | [`scroll_swipe.rs`](../../crates/ctk/src/scroll_swipe.rs), [`settle.rs`](../../crates/ctk/src/settle.rs) |
