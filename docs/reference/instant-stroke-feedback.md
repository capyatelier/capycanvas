# Instant stabilized stroke feedback

[Technical documentation](../README.md)

Paths under `artifacts/` refer to ignored local outputs, not files shipped in
this repository. See [publication notes](../development/publication.md#publication-checks).

[From pen samples to brush contacts](../internals/stroke-input.md) explains the
committed part and its tail, smoothing, the forecast and when a frame starts.
This page keeps the controls, the input each platform sends and the acceptance
criteria.

## Implementation status

The shared engine implements this model for every brush except stamps that mix
wet paint and simulated watercolor on a paint layer, which commit each
confirmed sample as it arrives and have no preview. Dry
source-over prediction uses a transparent sparse GPU overlay; dry erase,
non-normal blend, smudge, and liquify use an exact copy-on-write branch of the
touched sparse pages. Both paths invoke the same brush shaders as committed
drawing. A blender that is wide on screen instead previews only real input, at
the [shown size](../internals/blending.md#one-read-for-six-contacts).

The committed generator is never rewound. A configurable timestamp-bounded
suffix remains provisional, its generator is cloned from the finalized
frontier, and pen-up flushes the real suffix before removing the preview in the
same GPU submission. Disabling the feature commits each sample as it arrives,
except samples that still expect sensor updates, which wait in a preview batch
for at most the 50 ms sensor window.

## Goal

Drawing should feel like a physical pencil on paper: visible ink should reach the
stylus tip immediately, even when high-quality smoothing intentionally delays
final stroke geometry.

Two errors must be minimized together:

1. **Tip gap** — the distance between the displayed mark and the stylus position
   when the frame reaches the screen.
2. **Correction gap** — the difference between the provisional mark and the
   geometry that later becomes finalized. Large corrections make the tail swim,
   snap, or flicker even if it reaches the tip.

Eliminating only one error is insufficient. A raw line reaches the tip but can
look rough and move substantially when corrected; an ordinary delayed smoother
looks clean but visibly trails the pencil.

## Preview geometry

- For a brush that sweeps one contact along the path, force terminal coverage at
  the endpoint so contact spacing cannot leave a small hole. A brush that lays
  separate stamps shows only the stamps the stroke will paint there, at their own
  place, size and turn.
- Dirty damage is the union of the old and new tail bounds.
- The endpoint correction fades in from zero at the finalized frontier, which
  keeps position and tangent continuous.
- On pen-up, the modeler flushes to the final real position and commits that
  result without an intermediate blank frame.

## Destination-aware brushes

The same model extends to smudge and liquify by treating preview as
a speculative branch of all mutable brush state, not merely an alpha overlay:

```text
stable checkpoint = layer pages + material pages + brush state + dab state
preview state      = replay(provisional tail, fork(stable checkpoint))
```

Each update discards the old branch, commits newly finalized contacts, and
replays the bounded tail from the new checkpoint. Current destination-aware GPU
preview reads committed coverage, carries color within the provisional batch,
and writes only private color pages. Simulated watercolor on a paint layer has
no preview of its own: the engine commits each confirmed sample directly to the
[wash](../internals/watercolor.md) without an 8 ms hold or a preview batch.
Preview deliberately does not advance the committed paint load or deposit
persistent material state. Future time-evolving water/pigment fields must gain
equivalent private preview state.
Long-running diffusion, drying, or dripping should initially operate only on
finalized state.

Start with pencil and inexpensive dry ink, where the short tail touches few
pages and corrections are subtle. Extend to destination-aware brushes after
measuring replay cost and correction visibility. Never substitute an
approximate preview shader: provisional and finalized contacts must use the same
brush semantics.

## Correctness and acceptance

- Finalized output is independent of display-frame cadence and input batching.
- Provisional work never advances document history, random state, paint loads,
  or time-based paint accumulation.
- Dab spacing, texture randomness, pressure, tilt, and twist remain continuous
  across the finalized/provisional frontier.
- A swept mark ends at the presentation-time tip estimate, so the preview
  itself adds no tip gap. Separate stamps end within one spacing step of it.
- Provisional-to-final position, tangent, opacity, and color corrections are
  measured at p95/p99 and visually tested for swimming and texture flicker.
- Preview plus composition remains inside the 8.33 ms 120 Hz frame budget on
  each target device.

Prediction cannot know the literal future perfectly, particularly during fast
reversals. The product objective is therefore zero *visible* tip gap with the
smallest possible, smoothly distributed correction behind the nib.

## Runtime controls

`InstantFeedbackConfig` is interaction state and is snapshotted at pen-down; it
is not saved into a brush or document.

| Control | Default | Purpose |
| --- | ---: | --- |
| enabled | true | Zero-work bypass for interaction A/B tests |
| platform prediction | true | Prefer native/browser future samples |
| prediction horizon | 8 ms | Engine future interval; native samples have a separate 64 ms safety cap |

The rest of the tuning is fixed: an 8 ms replaceable real-input suffix, a
96 physical px zoom-independent distance clamp, full-strength endpoint tracking
with correction easing 1.5, no extrapolation below 12 physical px/s, and full
suppression at right-angle turns and reversals.

`CanvasEngine::render_frame_for(now, presentation)` is preferred when a platform
knows its expected presentation timestamp. Both values share the pen-event
monotonic timebase. `now` alone advances time-driven paint; `presentation`
selects the speculative endpoint. `render_frame_at` uses the configured horizon.

The **Prediction amount** slider defaults to 16 ms for new settings and Reset;
existing saved values are preserved.

**Smooth Motion** is the single shared predictor on every platform.

The predictor combines a recent acceleration fit with 100 ms of causal drawing
history. Sustained smooth motion supports stable reach; slow/medium detail keeps
prompt response without unnecessarily shortening steady lines. A bounded
correction field smooths the whole preview at matching future times, while stops
and abrupt direction changes release that memory promptly. Measured ink, sensor
values, native precedence and physical distance limits remain authoritative.

Reach continuity uses changes in turning rate across that history, so a
consistent curve can retain length without increasing geometric smoothing.
An isolated moderate speed dip carries less weight than consecutive deceleration.
Strong slowing and abrupt turns still revoke continuity immediately. A projected
stop releases correction memory 8 ms beyond the requested target, or 24 ms when
falling raw pressure corroborates an impending lift. Pressure remaining steady
never prevents a stop; measured braking, distance and stale-input bounds still
apply independently. Falling pressure alone does not cut a steady forecast short.

Smooth Motion filters visible display lead separately from curve geometry. A brief
fit-window confidence collapse may retain reach while recent drawing history
still supports continuation, with a missing fit bridged for at most 24 ms.
The newest observations always refit local geometry. The anchor join has its own
length, so cropping visibility cannot reshape the remaining curve. Frames with
no new input consume the previous forecast rather than advancing its endpoint;
policy changes, view changes, native takeover and stale input clear that memory.

See [recording and evaluation](../development/stroke-recording.md) for the
whole-preview metrics and regression bank. The chosen continuity behavior can
trade a small amount of instantaneous accuracy for smoother corrections.

The native-prediction switch appears directly below **Enable stroke prediction** on
every host. Android reports framework `MotionPredictor` availability for the
connected stylus; Web checks for `getPredictedEvents`; iPadOS uses UIKit predicted
touches. Linux and macOS
currently show a disabled switch. Capability
is transient and never overwrites the saved choice. When supported native
prediction is selected, **Prediction amount** and its
reset action are disabled. Native timing comes from its sample timestamps and presentation time.
Endpoint tracking is always full strength for both native and shared prediction.
Until the platform has sent a native sample for a kind of pointer (pen, finger),
that pointer uses Smooth Motion with its automatic 8 ms fallback, so a platform that
offers prediction but never sends any keeps Smooth Motion. After that, every contact of
that kind uses the native path from its start, and a frame whose newest event brought no
native samples continues from the newest real sample with Smooth Motion's trajectory
fit, as below. Turning native prediction off, or
losing support, restores the saved prediction time.

## Native lead and impending lift

Native samples are drawn like real input, except that a swept contact's predicted
tip from either source narrows to 75% of its width at its far end
(`native_and_engine_predicted_tips_share_one_taper`). When they end before the
requested time, Smooth Motion's trajectory fit continues from the last native sample, within
its confidence, braking and stop limits. The native samples and the continuation
share one length budget: 96 px or the measured stopping distance. The
continuation follows its own curve and gets what is left after the native
samples, or after the fit's own travel to the last native sample when that is
longer. The continuation needs a fit that agrees with the newest reports and ends
below 12 px/s, so it does not carry on past a stop, reversal or corner. When no
fit agrees, as often happens at a reversal or corner, the native samples may go
only as far as the pen moved in its newest report interval, scaled to the time
they look ahead, and never past 96 px. Smooth Motion uses the separate
motion-history and whole-preview correction handling described above.

Up to 16 raw pen-pressure observations over 24 ms are used to fit a falling trend,
before the user's pressure curve. At least three observations spanning 6 ms and
a net drop of 0.04 are required, with pressure still falling. Native lookahead is
capped at half the estimated time to zero pressure; Smooth Motion uses that
estimate to qualify its early-stop alarm. Steady light pressure, rebounds,
mouse/finger input, predicted samples, and late sensor corrections do not qualify.
Pen-up/cancel discards the history; no inferred lift alters document input.

These are conservative heuristics, not a calibrated lift detector. Shared tests
cover varying frame rates/zoom, jitter, stops/reversals, pressure curves and replay
identity. Physical pen feel still needs device
assessment; synthetic traces cannot establish that subjective result.

## Platform input mapping

All adapters submit historical/coalesced real samples first in chronological
order, followed by temporary samples tagged `LAYER_SAMPLE_PREDICTED`. A new real
sample atomically replaces the prior predicted suffix. If a capability is
absent, no placeholder records are synthesized by the adapter.

| Platform | Real history | Preferred prediction | Graceful path |
| --- | --- | --- | --- |
| Linux Wayland | every tablet-v2 motion/frame group | none in tablet-v2 | shared confidence-limited predictor |
| macOS | AppKit tablet/mouse events with pressure, tilt, and rotation | none documented for tablet points | shared predictor |
| iPadOS | `coalescedTouches(for:)` using precise locations | `predictedTouches(for:)` | shared predictor until UIKit first predicts, then shared trajectory fit when it returns none |
| Android | `MotionEvent` history and nanosecond timestamps | framework `MotionPredictor.predict()` on pen moves (API 34+) | shared predictor when unavailable/disabled or until the first samples; shared trajectory fit when none arrive after that |
| Web/Wasm | the active pen's coalesced samples from `pointermove`; frame time from `performance.now()` after admission | `getPredictedEvents()` from the same `pointermove` | shared predictor until the first predicted events, then shared trajectory fit when the list is empty |

UIKit estimated force/altitude/azimuth updates are a separate sensor-correction
concern. Adapters must preserve their stable sample identity. The engine amends
only samples it has not finalized, without changing prediction flags or committed
document semantics; see the [input correction contract](../internals/input.md).

## Latency gate and lower bound

The disabled branch performs no prediction or contact replay; it draws a preview
only for samples that still expect sensor updates. Enabled prediction necessarily evaluates and
rasterizes the contacts that make the future mark visible. Topmost source-over
dry paint draws predicted contacts directly after composition and allocates no
preview pages. One destination-aware batch reads committed pages and writes only
the damaged preview rectangle. Exact erase and uncommon multi-batch cases copy
only the damaged GPU region needed by their private branch. All cases use the
existing single contact upload and GPU submission, bounded to the union of
old/new tail damage. No canvas pixel is processed in host memory.

The dry-brush milestone result is recorded in
`artifacts/benchmarks/instant-feedback-dry.md`.
The final all-brush on/off matrix is recorded in
`artifacts/benchmarks/instant-feedback.md`.
On the recorded 4K/32-layer run, every enabled p99 is at most 5.025 ms, every
brush passes the 8.33 ms gate, and every tip-gap p95/p99 is 0 px.

## References

- [Google Ink Stroke Modeler](https://github.com/google/ink-stroke-modeler)
- [Apple predicted touches](https://developer.apple.com/documentation/uikit/uievent/predictedtouches%28for%3A%29)
- [Apple coalesced Pencil touches](https://developer.apple.com/documentation/uikit/getting-high-fidelity-input-with-coalesced-touches)
- [Windows pen history](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getpointerpeninfohistory)
- [Android MotionEvent history](https://developer.android.com/reference/android/view/MotionEvent.html)
- [Android MotionPredictor](https://developer.android.com/reference/android/view/MotionPredictor)
- [Wayland tablet-v2](https://wayland.app/protocols/wayland-protocols/480)
- [W3C coalesced and predicted pointer events](https://www.w3.org/TR/pointerevents/#coalesced-and-predicted-events)
- [Krita freehand brush smoothing](https://docs.krita.org/en/reference_manual/tools/freehand_brush.html)
