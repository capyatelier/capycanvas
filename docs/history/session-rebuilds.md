# Reducing rebuilds of renderer-independent session code

[Design history](README.md)

**Proposal, 2026-12-13.** Move smooth drag zoom arithmetic out of
`UiSession<R>` and measure the cost of editing it. Keep the session generic
and the renderer statically dispatched. Expand the change only if a repeatable
build-time saving justifies the new boundary.

## Why a small edit can take 49 seconds

[`UiSession<R>`](../../crates/layer-ui/src/session.rs) owns both a
renderer-independent `UiState` and a `CanvasEngine<R>`. Rust generates
specialized versions of session methods for each concrete renderer. The drag
zoom calculation uses only pointer positions and settings, but it lives inside
the generic `navigate_pointer` method. Editing that calculation can trigger
optimization in both host crates.

In the Linux `dev-perf` build at `9b2ab5ab8c`, the two host libraries contained
**840 session method names in common**. The table gives selected machine-code
sizes in bytes from the libraries' demangled text symbols (`nm -S -C`).

| Method | `layer-host` with `AttachedRenderer` | `layer-ui-owner` with `RenderWorker` |
| --- | ---: | ---: |
| `dispatch_admitted_action` | 255,422 | 255,548 |
| `frame` | 49,396 | 48,782 |
| `catalog_entries` | 45,285 | 45,285 |
| `route_input` | 35,311 | 35,274 |
| `navigate_pointer` | 1,359 | 1,359 |

Matching names show where the compiler produces two specializations. Equal
sizes alone tell us little about whether the instructions or behavior match.
The linker can discard unused functions after both crates pay to compile them.
The two compilations overlap, so their durations cannot be added to estimate
wall time.

## Evidence from warm builds

Measurements on 2026-12-13 used Linux, an AMD Ryzen Threadripper PRO 9995WX,
Rust 1.100.1 and the [combined editor and photo reader build](../../apps/layer-linux-gpu/run.sh).
The source was `32693ab3d5` with the revision extraction that landed in
`d6e321e62d`. Each cell averages one numerical edit and its reversal in
[`navigation.rs`](../../crates/layer-ui/src/navigation.rs), with a warm cache
and a constant dirty revision marker.

| `dev-perf` codegen units | Pinch curve in `PinchAnimation::progress` | Drag zoom in `UiSession<R>::navigate_pointer` |
| --- | ---: | ---: |
| 16 throughout | 20.9 s | 49.1 s |
| 128 in `layer-ui` and both hosts, 16 elsewhere | 16.7 s | 49.2 s |
| 128 only in `layer-ui`, as shipped in `9b2ab5ab8c` | 17.4 s | Unmeasured |

The two edits exercise different functions. One build that restored the zoom
multiplier overlapped another compilation. The gap between columns cannot
predict the saving from moving the same calculation. The projected 25–35 s
range for shared input edits remains a hypothesis.

## First experiment

Move the scale calculation into an ordinary method on
[`ZoomDirection`](../../crates/layer-ui/src/zoom_tool.rs). It already owns
the horizontal and vertical distance rules. Pass the two positions, viewport
scale and zoom speed. Preserve the order of division, multiplication, clamping
to ±10 and exponentiation. Return a single scale factor.

Keep contact phases, drag thresholds, click and area modes, the press anchor,
locks, camera synchronization and change reporting in the session. The helper
needs no engine borrow, allocation or dynamic dispatch. Moving the same
generic method to a different file would leave its renderer dependency intact.

1. Warm the [development profile](../development/environment.md#build-profiles)
   independently on the original and extracted implementations. Use the same
   compiler, features, machine and revision marker. Build both binaries together.

   ```sh
   cargo build --locked --profile dev-perf --timings \
     -p layer-linux-gpu -p layer-linux-common --bin layer-linux-gpu --bin capy-photo-reader
   ```

2. In each implementation change the drag multiplier from `0.01` to `0.011`
   and back. Repeat at least three pairs. Compare median wall time and the
   code generation phases of both hosts. Exclude cold builds and lock waits.
   If the hosts still regenerate the calculation, check cross-crate inlining.
3. Restore the original multiplier. Run
   `cargo test --locked -p layer-ui --lib zoom`, including
   [`zoom_drag_uses_horizontal_distance_and_retains_the_press_anchor`](../../crates/layer-ui/src/navigation_tests.rs).
   Verify vertical direction, extreme deltas and zoom locks. Compare the same
   zoom gestures on the same hardware under the [motion measurement rules](../performance/measuring.md).

## When to expand the work

If the control still takes about 49 s, a median below 25 s with
both hosts reusing optimized code and unchanged interaction and frame timing
would justify another extraction. If the gain is small, stop and inspect the
remaining compiler work.

Rough engineering estimates put the zoom experiment at **2–4 hours** and
several targeted extractions at **3–7 days**. Prefer calculations that take
plain values or borrowed UI state. Command dispatch and frame processing mix
mutable document access, ordering and renderer calls. A session and engine
redesign could take **2–4 weeks** and would need separate evidence that these
dependencies prevent smaller changes from paying off.
