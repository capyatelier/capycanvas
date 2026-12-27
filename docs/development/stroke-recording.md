# Stroke recording and prediction datasets

Open **Diagnostics → Start stroke recording**, draw normally, then choose
**Stop stroke recording** and pick where to save the `.capystrokes` file.
Recording also stops by itself at ten minutes or the 32 MiB pen input budget,
including when Diagnostics is hidden, and the save dialog opens. Every host
saves through the shared owner: it opens the platform's save dialog or picker,
writes local paths atomically and hands the bytes to files without one, such as
Android documents and browser file handles. Browsers without a save picker
download the file. Where the save picker empties the file it opens (the web's
`showSaveFilePicker`), the recording is compressed before the picker opens, and
if the browser no longer counts the click as a user gesture by then, the button
becomes **Save stroke recording** instead. Cancelling or failing a save also
keeps the recording behind that button. Recordings remain in memory until saved
or the window is closed. The recording button uses the standard flat 26-unit
panel control style in docks, floating panels and drawers on every platform,
including its Stop and Save states.

Starting a recording also captures the drawing as it is at the click, as a
`.capy` package made by the same capture and packaging that saving uses. The
packaging runs on the file lane, and saving the recording waits for it. While
the drawing can't be captured, for example during a canvas operation, Start
reports why and nothing records.

Capture follows the window across document switches. It records canvas input
delivered by the platform adapter, including coalesced/history samples, hover,
pressure before brush mapping, tilt, twist, distance, device/contact identifiers,
sequence tokens, phase, flags and native predictions delivered to the engine.
These are platform API values converted to shared units, not USB/HID packets.
Unavailable axes remain the adapter's zero values. Input already filtered by
the OS/browser cannot be recovered. Browser hover uses the cursor event stream;
stroke history uses the coalesced/raw pointer stream.

The companion predictor log captures the exact processed real/native/stationary
samples, corrections, pressure observations, resets, policy and physical-surface
transform at each query, and actual frame/requested timestamps. It makes replay
independent of brush settings, input batching and display cadence on the replay
machine. Raw records retain the input view transform and authored pressure controls.
Raw tilt remains the native projected angles; processed predictor samples and
each contact's settings record carry the applied tilt calibration. Use the
processed stream for predictor replay. Version 4 recordings have no settings
records, so their raw tilt cannot be calibrated again.
Estimated corrections retain their original observation's pressure response,
including corrections delivered before the engine processes that observation.
Contact end markers distinguish cancellation from a recording interrupted mid-stroke.
If capture starts during an existing contact, raw input is retained immediately;
predictor replay begins with the next full contact. Empty recordings and contacts
without prediction queries are valid.

The recording holds the drawing as it was at Start, and its pen input reveals
what was drawn after. No rendered prediction is stored. There is no upload or
automatic on-disk retention.

## Binary format v5

`.capystrokes` starts with the eight ASCII bytes `CAPYPEN5`, followed by one gzip
member. The decompressed stream contains repeated `[u32 little-endian length,
payload]` frames. Payloads use the pinned bincode 2.0.1 serde codec with its
standard configuration: little endian, variable-length integers, exact IEEE
floating-point values. Enum and field ordering in
`crates/layer-engine/src/recording.rs` and `recording/schema.rs` is the versioned
wire contract. Changing that order or schema requires a new format version.

Records are metadata, raw input, contact begin, predictor event, contact end,
footer, contact settings and picture chunk. The stream starts with the metadata
JSON string, then the starting picture's `.capy` bytes in order, in chunks of at
most 60 KiB, then the pen records in delivery order, and ends with the footer:
the preceding record count, elapsed duration in nanoseconds and stop reason.
Gzip's CRC, framing, counts and bounded decoding reject damaged/truncated
recordings. The 32 MiB limit applies to pen records before compression; the
picture is outside it, up to 1 GiB. `CAPYPEN4` files, which have no picture or
settings records, still read. All clocks are monotonic, never wall time.
Raw sample timestamps retain the host's nanosecond clock; arrival timestamps
are relative to recording start. Predictor times are contact-relative. Preserve
delivery order, repeated timestamps, backward timestamps and prediction flags.
Never sort inputs before replay or use native predictions as ground truth.

Each contact begin is followed by a JSON settings record for the contact the
engine started. Together with the picture and the raw input, it is what replay
needs to paint the same strokes:

| Field | Meaning |
| --- | --- |
| `stroke` | The engine's stroke ID, which seeds the brush's randomness |
| `tool`, `brush`, `preset` | Stroke tool, configured brush before pen input resolves it, and built-in preset ID or `null` |
| `pressure`, `tilt` | The contact's pressure curve and tilt calibration |
| `feedback`, `ruler_snapping`, `retouch`, `clone_source`, `paint_color` | The remaining per-contact engine settings |
| `layer`, `target`, `selected_layers` | Working layer, painted source and layer selection, as portable IDs that survive save and reopen |
| `selection` | Whether a working selection limited the paint; the selection is not in the picture, so replay paints that contact unclipped |

Raw records hold every input the window delivered. Replay feeds only the input
of contacts that have a begin record; hover and input that other tools consumed
never reached the engine. Imported brush tip and grain images are not recorded.

Capture allocates its bounded byte buffer when started, appends binary records
and performs no compression in input callbacks. Contact settings are serialized
only while recording. Estimated-pressure metadata is bounded to 8,192 pending
tokens. Saving compresses on the file lane. Once a successful save is
acknowledged, the buffer and picture are released.

## Replay and training export

From the repository root:

```sh
cargo run -p layer-engine --release --features prediction-bench \
  --example prediction-replay -- capture.capystrokes > prediction.csv
cargo run -p layer-engine --release --features prediction-bench \
  --example stroke-recording -- dump capture.capystrokes > records.jsonl
cargo test -p layer-engine --features prediction-bench --lib
```

`dump` emits every record except the picture and contact settings as JSON
Lines, including raw input, for Python or other training pipelines. Split
training and evaluation by recording, not by neighboring samples from the same
stroke. Keep hover, predicted input and
interrupted contacts distinguishable when preparing labels.

Replay runs the current Smooth Motion predictor, including its corrections and
native-prediction precedence, on the recorded inputs, policies and query timing.
It writes per-query CSV to stdout and summary diagnostics to stderr;
`--frames frames.jsonl` additionally exports the entire preview and causal
actual-sample replacements. Policies record only the runtime controls; the fixed
Smooth Motion tuning is not stored.

## Replaying a recording as video

`gpu-bench --replay` paints a version 5 recording through the engine, starting
from its picture. Give the scene file a `recording` path, relative to the scene
file, instead of `canvas` and `strokes`:

```json
{"recording": "blend.capystrokes", "lead_s": 1.0, "capture_fps": 30, "until_s": 12}
```

```sh
cargo run --locked --release -p layer-bench -- --replay scene.json out
```

`lead_s` is how long the picture shows before the first contact. The other
fields keep their meaning: `frames_per_second`, `capture_fps` for the frames
written to `out/frames/`, `until_s` and `snapshots_s`. `capture_from_s` skips the
frames before a time, except the first. Input plays in delivery
order at its recorded times after the lead, with timestamps moved onto the
replay clock, and each contact first gets its recorded settings, layer and view.
Hover and input that never became an engine contact are skipped. Contacts on a
layer the picture doesn't have are skipped, and contacts painted inside a
selection replay unclipped; both are reported on stderr.

The replay also writes `out/recording.json`:

```json
{
  "canvas": {"width_px": 2048, "height_px": 1536},
  "contacts": [
    {"start_s": 1.0, "end_s": 1.42, "tool": "Brush", "brush": "Soft Blender",
     "bounds_px": [312.5, 220.0, 980.0, 610.5]}
  ]
}
```

Times are in video seconds, the clock of `lead_s` and the frames. `tool` is
`Brush` or `Eraser`. `brush` is the built-in brush's English name, or `null` for
the artist's own brushes. `bounds_px` is `[left, top, right, bottom]` in canvas
pixels: the contact's input points widened by half the brush diameter and
clipped to the canvas.

## Filming the whole app

`capy-film` runs the app without a window on a stepped clock and writes what it
shows as numbered PNG frames, so a video of any tool, panel or filter needs no
display and never drops a frame:

```sh
cargo run --locked --release -p layer-ui-driver --bin capy-film -- 972 594 2 < requests.jsonl
```

The arguments are the logical window size, the scale and an optional refresh
rate. Add `--hdr` to film as on an HDR screen: a 16-bit or 32-bit float drawing
is then saved as half-float NumPy `.npy` pictures of the same name, in extended
sRGB with 1.0 as plain white, so light brighter than white is kept.

Add `--live` to run the app in real time instead, on its own threads. `play` then
sends each cue at its time and saves what the canvas shows at each frame's time,
as a screen recorder does, so a frame the app didn't finish in time repeats the
one before. Its answer lists in `presents` how many pictures the canvas had shown by
each frame, and in `late_s` the longest a frame was saved after its time.

Add `--storage FOLDER` to let the app keep files in that folder. Brushes imported
from a file need it: their tip pictures are stored there before they can paint.

Each input line is one JSON request, and each gets one JSON line back, with
an `error` when the app refuses it:

| `do` | What it does |
|---|---|
| `canvas`, `open`, `choose` | Start a drawing of `width` × `height`, open `files`, or answer the next file dialog with `files` |
| `act`, `press` | Send a `UiAction`; `press` sends it through the control on screen that offers it |
| `settings` | Replace the app settings |
| `state`, `tree` | Report the camera, layers, tool settings and layout, or every control's role, label, value and place |
| `shot` | Save one picture to `file`, cut to `crop` |
| `play` | Play `cues` until `until_s` and write `frames` at `fps` |

A cue has a time `at` and one input: `act`, `press`, `pen`, `pen_leave`,
`touch`, `mouse`, `mouse_leave`, `files` or `key`. Positions are logical window
points. `files` carries `files` over the window: phase `down` brings them in,
`move` carries them and `up` drops them.
`hold` makes `play` wait for each frame to finish drawing before it moves on; use
it for heavy filters.

## Evaluating visible stability and tracking

```sh
cargo build -p layer-engine --release --features prediction-bench --examples
python3 tools/prediction/replay-bank.py --output artifacts/strokes/bank --analyze --check
python3 tools/prediction/preview-player.py artifacts/strokes/bank/wacom-pro-27
# Optional comparison against a saved export from another revision:
python3 tools/prediction/analysis.py records.jsonl frames.jsonl \
  --before previous-frames.jsonl --output artifacts/strokes/comparison
```

Full analysis needs NumPy. The interactive player is a standalone HTML file;
`--before previous-frames.jsonl` adds a synchronized comparison pane. Comparisons
validate contact/query IDs, timing, delivered inputs and native precedence.
Generated reports, frame exports and players belong in ignored `artifacts/`.

Endpoint RMS and endpoint-error changes are useful diagnostics, **not flicker
scores**. A frame-to-frame change can be correct convergence or normal forward
travel. The evaluation therefore measures these distinct behaviors:

| Behavior | Measurement |
| --- | --- |
| Oscillating preview | Opposing residual revisions over three frames at identical future times, integrated over the body and separately at the sensitive tip |
| Abrupt correction during ordinary motion | Whole-preview correction acceleration at fixed future times, excluding forward pen travel; sudden turns/braking are classified separately |
| Unproductive correction or one-frame flash | Displacement that does not reduce geometric error, and incorrect ink withdrawn on the next frame; report body and tip |
| Sudden loss of preview length | Missing useful coverage after transporting the old preview by actual pen travel and crediting removal of old error; score body and tip separately on steady lines and curves |
| Ghosts at curves, stops or reversals | Distance from all predicted points to the eventual local path, including braking exposure |
| Stable but lagging preview | Uncovered pen distance and signed endpoint lag at common query+0/8/16/24 ms clocks, independent of a model's chosen horizon |

Classification uses seven ground-truth positions at 8 ms intervals around each
query. Overlapping 16 ms chords reduce quantization noise. Turn magnitude,
changes/reversals in curvature and path efficiency distinguish steady lines,
smooth curves and changing-direction motion. Speed is a separate axis: below
600 px/s is slow, below 1,400 px/s medium, otherwise fast; below 60 px/s is micro
motion. Thus a slow straight line is not penalized as an erratic detail stroke.
Ground-truth classification is retrospective and is never available to the
predictor. All distances use the recorded physical-surface transform.

The steady-continuation classes additionally require forward 16 ms chords to
retain at least 75% of recent speed. This excludes braking from the cutback
objective without excluding ordinary curvature. Labels depend only on recorded
truth, never pressure or a candidate's output. Severity CSV rows include both
tracking categories and the separate retreat categories.

Reports include severity counts, duration, episodes and eligible time. Query
counts are windows, not independent mistakes. Gaps and missing truth remain
unscored rather than being filled with invented future input. Version 5 of the
stability snapshot follows each initial preview across later frames, including
its settlement into measured ink. A withdrawn tail moves to the remaining
endpoint; it is not discarded from scoring. This catches long → absent → long
flashes and makes short-lookahead revisions visible. Optional paired comparisons
use the common initial preview support. The version migration remeasures the
frozen pre-change outputs, without changing the other reference values or budgets.
The per-tablet regression gate guards stability, tracking, ghosts, braking and
scoring eligibility together. It must not be passed by shortening the preview.
The Rust summary preserves endpoint RMS and prediction coverage guards.
Chosen-horizon means remain diagnostics: their targets change with the
predictor, and shorter horizons can improve them while making tracking worse.
The Python bank gates full-preview severity and common-clock tracking instead. More gradable boundary queries are allowed; lost scoring coverage is not.

These captures do not contain GPU presentation timestamps, brush raster, opacity
or texture; centerline metrics and display-delay sweeps do not establish actual
pen-to-photon latency or replace physical pen assessment.

### Speed-sensitive cost

`speed_weighted` reports physical threshold rates alongside penalties weighted
by `600 / max(speed_px_per_second, 60)`, using the same retrospective truth speed
for both algorithms. An equal displacement costs twice as much at 300 as at
600 px/s, and ten times as much at rest. The floor prevents division by zero.
Cost is the time integral of weighted **squared** displacement divided by actual
eligible seconds, so slowing a trace raises its cost even if every error is
unchanged. This is an explicit optimization preference, not a calibrated model
of perception. Report raw exposure too; the weighted percentage has a different
denominator and must not be described as physical seconds of flashing.

`transient_peak` counts either incorrect ink disappearing next frame or useful
preview reach being withdrawn, anywhere in the preview (tip or body RMS).
`transient_cost` uses the larger of those two displacements per region, with
two-thirds tip and one-third body squared-error cost. It does not add overlapping
failures twice. Both measurements and speed must be available; eligibility is
reported and guarded. Ghost geometry, correction oscillation/shock, and fixed-clock
tracking remain separate to prevent a stable but inaccurate/lagging model from
winning through this score alone.

Smooth Motion uses 100 ms of drawing history. Its continuity controller separates
curve geometry from visible reach: a changing confidence window need not abruptly
withdraw otherwise useful ink. Stop/turn evidence releases that memory promptly.
Falling pressure qualifies a motion alarm; varying pressure alone does not shorten
a steady stroke. Fit-window confidence and physical stopping evidence serve
separate purposes. Native predictions keep their platform precedence.

See the [tablet bank guide](../../crates/layer-engine/tests/data/README.md) for
capture naming, hash-bound baselines and adding recordings from other tablets.

## Host regression checks

- Shared: `cargo test -p layer-engine --features prediction-bench --lib`,
  `cargo test -p layer-ui --lib`, and
  `python3 -m unittest discover -s tools/prediction -p 'test_*.py'`.

Device harnesses must target an explicit device serial and isolated application
state. Synthetic stylus delivery verifies the input path and save controls, not
physical pen feel or sensor accuracy.
