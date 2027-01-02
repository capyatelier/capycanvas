# Input and stroke feedback

[Technical documentation](../README.md) · [Architecture](../architecture.md)

Pen APIs deliver more than a stream of cursor positions. A callback may include
older samples collected between frames, predicted future positions or corrections
to an earlier estimate. The input layer preserves those distinctions so the shared
engine can produce consistent strokes without discarding useful device data.

## Platform records

The [input contract](../../crates/layer-engine/src/input.rs) represents pen phases,
position, pressure, available angular axes, timestamps and flags. Each adapter
converts its native units into that contract and preserves chronological order.
History delivered with an event is often called *coalesced input*; it is measured
input that should not be confused with prediction.

Shared numerical admission drops samples with non-finite coordinates or pen
axes before cursor, tool and recording consumers. A damaged real release
finishes a painting stroke using the last valid sample. Damaged predictions and
corrections leave the real contact intact. The session retains at most sixteen
contacts in storage allocated once when it starts. Packed batches preserve
valid siblings; malformed native structures finish their matching painting contact.
Packed adapters use `PointerBatch` to validate estimate metadata and decode
contact starts before forwarding numerical samples. Stale document revisions
leave the current contact alone.
The ctk app routes a damaged current Move through its latest eligible valid historical
sample and retains historical paint order.

With the Android adjustment panel attached, convert both windows' samples
to main-view coordinates. Pin the presented hits on press. `MotionJoin`
releases through the previous event-time cutoff. For equal timestamps,
`ctk-android/src/motion.rs` preserves each window's order and uses
`motion_phase` to order the same device across windows. Keep predictions
with their Move. Drop a hover exit only for a matching simultaneous enter
in the other window.

`PenEvent.tilt_radians` contains signed barrel angles projected onto the surface
XZ and YZ planes, as in [Pointer Events](https://www.w3.org/TR/pointerevents/#converting-between-tiltx-tilty-and-altitudeangle-azimuthangle).
Android converts its scalar inclination and tip orientation into those projected
angles; UIKit derives them from altitude and azimuth. Shared `to_stroke_point`
converts the projections into a barrel-direction vector whose length is the
physical inclination from the surface normal, in radians. Camera rotation and
reflection act on that vector without changing its length. Painting, hover,
prediction and estimate corrections share this conversion. Authored `StrokePoint`
tilt retains that vector, so replay does not convert it again. At exactly flat
dual-axis projections, the otherwise ambiguous direction is the signed diagonal.
The [pen tilt editor](../ui/pen-tilt.md) applies per-device response and axis
correction after physical tilt conversion and before the canvas transform.
Each contact captures that calibration with its pressure response.

Input also identifies the camera transform used when it was collected. Queued
samples must not move to a different document position merely because the camera
changed before they were processed. The shared engine converts surface positions
into document coordinates using the appropriate view information.

The platform collects input without waiting for a completed GPU frame. A bounded
queue carries drawing records to the engine owner. On the single-threaded browser
client, the same responsibilities run on one event loop; a thread is not required
by the shared contract. Shared ownership ignores secondary contact boundaries and
unrelated device cancellations during ink. Focus or capture loss and the hard
point limit finish the drawn prefix; explicit editing Cancel commands retain rollback.
Hosts preserve native identity instead of treating every gesture cancellation as blur.
`buttons_and_keys_preserve_an_owned_stroke` covers this policy without a window.
`another_down_keeps_the_owned_stroke_and_captured_settings` covers direct engine admission.

Native Pointer routing still receives withdrawn fingers after sample admission.
Only raw drawing ingress suppresses their samples, so navigation and release
continue while a withdrawn stroke cannot operate the picker.

Touch timestamps are ordered within each contact. Coalesced histories for
different fingers can overlap in time when a host delivers each pointer's batch
separately. Canvas and layer gesture recognition validate each finger's timestamp
independently and keep the greatest timestamp for group timing. Reversing time
within one contact still cancels recognition.
Hosts can omit unchanged layer-contact positions while preserving every changed
position, press, release and cancellation. Holds use the shared frame clock;
stationary native reports must not fill the command queue.

## Drawing and navigation

`UiSession` determines whether an interaction belongs to a drawing tool, camera
navigation or a native control. Tool selection, pressure response and navigation
rules remain shared. Native widgets retain their own focus, text editing and
accessibility behavior.
The shared [navigation contract](../ui/shared-ui.md#drawing-and-navigation) also
keeps zoom/rotate/pan contacts owned until release, independently of held keys.

Pen side buttons arrive as `pen_button` input, never as pen samples, and do
nothing until the artist binds them ([pen buttons](../ui/settings.md#touch-gestures-and-pen-buttons)).
Pressing or releasing one must not interrupt, finish or restart a tip or eraser
stroke, or start mouse navigation; a bound hold applies after the stroke
ends. Action shortcuts are disabled during ink; Escape can explicitly cancel an editing gesture. Adapters filter native button transitions before gesture arbitration and
preserve tip and eraser identity. Apple Pencil double-taps and squeezes arrive
the same way as `stylus_action` input, carrying the system's choice
([Pencil gestures](../ui/settings.md#touch-gestures-and-pen-buttons)).

Some pens, such as the Wacom Pro Pen 3 on Android, report the final up event at
the last move's position with nonzero pressure. Adapters keep the raw values;
the [brush engine](brushes.md#stroke-smoothing) ignores the up event's pressure.

Native control pickup follows the [drag and reorder convention](../ui/drag-and-reorder.md).
Preserve actual device identity: pen requires the touch-style hold before list
reordering, mouse does not, and every device must hold before reordering a tile.
Handles and title/tab bars drag without a hold. These UI rules do not delay
painting, canvas navigation, or direct manipulation controls.

Once a gesture becomes a stroke, the [brush engine](brushes.md) evaluates its
sensors and places dabs. Adapters should not add another layer of brush smoothing
or pressure behavior that changes the brush between platforms.

## Prediction and corrections

Prediction estimates where the pen will be when the next frame is displayed.
The shared [feedback implementation](../../crates/layer-engine/src/feedback.rs)
can use platform predictions where supplied and shared prediction otherwise.
Preferences control this behavior.

Each stroke captures its input policy at pen-down. Mouse and confirmed
screenless tablet input have no prediction lead beyond the latest real sample,
while enabled [smoothing preview](brushes.md#stroke-smoothing) still compensates
for the curve's delay. Display pens keep the configured lead. Turning Stroke
prediction off disables both the input lead and smoothing preview; committed
smoothing still applies.

Linux uses tablet properties, Windows uses the native pointer device type,
and Android uses [indirect stylus sources](https://developer.android.com/reference/android/view/InputDevice#SOURCE_MOUSE)
to identify screenless tablets. [Browser Pointer Events](https://www.w3.org/TR/pointerevents/#dom-pointerevent-pointertype)
and [AppKit](https://developer.apple.com/documentation/appkit/nsevent) do not
identify whether a pen tablet has a display; unclassified pens keep the configured
lead. Adapters preserve pressure, tilt and eraser identity for indirect pens.

Predicted contacts affect a temporary preview, not saved artwork or undo history
([committed contacts and the replaceable tail](stroke-input.md#committed-contacts-and-the-replaceable-tail)).

An estimated-sample correction is different: it updates an earlier observation,
such as Apple Pencil pressure or position that UIKit initially estimated. The
[correction model](../../crates/layer-engine/src/corrections.rs) applies it only
to occurrences the persistent brush has not consumed yet: the raster stroke's
uncommitted suffix, or a vector line before its path is committed. Each occurrence
keeps the original observation's camera, layer offset, ruler, pressure and tilt
calibration and its own elapsed time. An unresolved estimate holds back
persistent ink for at most 50 ms of sample time, with or without stroke
prediction; there is no wall-clock deadline.
A pen-up whose uncommitted samples still expect updates waits for them at every
smoothing strength, at most 32 ms after the latest one, so the stored stroke keeps
the measured lift (`pencil_lifts_take_the_force_corrections_that_follow_them`).
Until then, the pen-up sets each of those samples' force by interpolating in time
from the newest sample whose force is final to the pen-up's own force, reached at
the last sample before the pen-up; a sample whose update never arrives keeps that
force.
Once an occurrence's ink is committed, a later update for it is ignored: committed
ink, its raster root and its Undo step never change, and no correction restores or
replays a stroke. Corrections are routed by their flag before any phase handling,
keep their place in the input queues and never wait for an original pen-up's
capture or backing. `a_quick_hatch_keeps_each_stroke_as_it_was_first_committed`
and `estimate_copies_change_only_where_still_uncommitted` in
[`canvas.rs`](../../crates/layer-engine/src/canvas.rs) cover the boundary.

The [detailed feedback reference](../reference/instant-stroke-feedback.md) records
input mappings and acceptance criteria. Physical pen testing remains necessary:
injected pointer events do not establish that a driver supplies real pressure,
tilt, hover or correction records correctly.
