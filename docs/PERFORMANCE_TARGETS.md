# Performance targets

[Technical documentation](README.md)

Capy Canvas aims for a minimum sustained frame rate for every brush, tool and
movement on three kinds of tablet. This page starts with the results, then covers
the goals and how to test them. The [detailed references](#details) hold every
measurement and the hardware specifications.

## Where we stand

These are the newest results on our three reference tablets, painting on a photo
that fills the tier's canvas. **Bold** meets the target rate.

| | Low: TCL TAB 11 Gen 2 | Mid: Wacom MovinkPad 11 | Top: Wacom MovinkPad Pro 14 | Measured |
| --- | --- | --- | --- | --- |
| Canvas | 12 MP | 24 MP | 61 MP | |
| Target rate | 60 | 90 | 120 | |
| Pencil, 9 px at 25% zoom | **156**/s | **311**/s | **381**/s | 2026-11-21 |
| G-Pen, largest size we aim for | **61**/s at 1024 px | 75/s at 1536 px | **176**/s at 2048 px | Low 2026-12-21, others 2026-10-11 |
| Painterly Blender, 512 px | 4/s | 10/s | 97/s | 2026-12-25 |
| Pan | **59** fps | **89** fps | **119** fps | 2026-12-23, Top 2026-10-24 |
| Pinch to zoom in | 56 fps | 84 fps | 106 fps | 2026-12-23, Top 2026-10-24 |

Panning and zooming count as met from 95% of the target. Brush rates count
finished canvas updates, so they can be higher than the screen's refresh rate.
The test pen delivers about 200 positions a second. None of these numbers is pen
latency, which has [its own page](performance/responsiveness.md).

Two more results:

- **Gigapixel images.** Pan and zoom run at 116–120 fps on the MovinkPad Pro 14
  with a 131,072 × 8,192 panorama. Two Windows laptops reach only
  [6–20 fps](history/perf_followups/renderer-followups.md) on the same picture.
- **Panels.** Dragging the hue ring in the Color panel runs at 119 fps on the
  MovinkPad Pro 14. Panning the same HDR drawing runs at
  [94 fps](performance/top-tier.md#operations).

The largest gaps:

- **Many wet and blending brushes** fall behind the pen at 512 px.
- **Zooming a large photo** misses the target on all three.
- **Large G-Pen strokes** miss it on the mid tier.
- **Many interface motions**, such as resizing panels, haven't been measured on
  the tablets since the move to `ctk`.

[Known gaps](performance/known-gaps.md) has the full list, and the
[measurement log](performance/log.md) has the comparisons behind each change.

## Goals

| | Low | Mid | High (optional) | Top |
| --- | --- | --- | --- | --- |
| Reference device | TCL TAB 11 Gen 2 (9465X) | Wacom MovinkPad 11 (DTHA116) | Samsung Galaxy Tab S7 (SM-T878U) | Wacom MovinkPad Pro 14 (DTHA140) |
| GPU, memory bandwidth | Mali-G52 MC2, 14.4 GB/s | Mali-G57 MC2, 17.1 GB/s | Adreno 650, 43.8 GB/s | Adreno 735, 67.2 GB/s |
| Target canvas | 12 MP, 4248 × 2832 | 24 MP, 6000 × 4000 | 36 MP, 7360 × 4912 | 61 MP, 9504 × 6336 |
| Minimum sustained rate | **60 fps** | **90 fps** | **120 fps** | **120 fps** |
| Simple brushes guaranteed to | 1024 px (goal 2048 px) | 1536 px | 2048 px | 2048 px |
| Complex brushes guaranteed to | 1024 px | 1024 px | 1024 px | 1024 px |
| Very complex brushes guaranteed to | 512 px | 512 px | 512 px | 512 px |

- **Every motion holds the tier rate on the tier canvas.** That includes strokes,
  pan, zoom and rotate, transform and placement drags, selections, slider
  scrubs, panel drags and animations.
- **Only moving frames count.** A still frame, such as the one after a drag is
  released, may be slow unless it delays the next motion. Motion starts at the
  first frame after a gesture is recognized, such as two fingers passing touch
  slop; the wait before it is a start latency.
- **Brushes are guaranteed by class.**
  - Simple: dry deposit from one tip, such as the G-Pen, pencils, Airbrush and Eraser.
  - Complex: textured or bristle work, such as Pastel Block, Scrape and Paper Towel.
  - Very complex: brushes that sample the canvas or keep paint state, such as wet
    paint, watercolour, Smudge and Liquify.
  - Every brush must reach its tier's rate at up to 512 px or more.
- **Full-screen filters are soft targets.**
  - They may run slower only when arithmetic shows the hardware cannot deliver
    them, and no valid approximation exists.
  - Previewing at display resolution while a control moves counts as a valid
    approximation.
- **Painting through a live filter has its own gate.** Cheap filters must keep
  the tier rate using incremental evaluation. More expensive filters may qualify
  for a lower rate of fresh filtered results only under the
  [live-filter gate](performance/measuring.md#live-filter-performance-gates):
  measured hardware costs, no adequate faster approach, bounded result age and
  refinement, and responsive input/navigation. Fast/Medium/Slow are engineering
  expectations, not automatic exemptions or user-selectable quality settings.
  An accepted slower result is recorded as an exception, never as meeting the
  ordinary tier target. Wasteful algorithms do not qualify for an exception.
- **Hardware at or above a tier must meet that tier's targets.** To place a
  device, compare its memory bandwidth and GPU throughput with the
  [tier hardware](performance/hardware.md).
- **The High tier is optional.** Its targets guide work on Snapdragon 865-class
  tablets, but a change need not measure or meet them to qualify. Hardware
  between Mid and Top must still meet the Mid targets.

Phones use the same hardware rule. The Galaxy Note 10 (SM-N970U1, Adreno 640)
is the low-tier phone reference at 60 fps, including phone chrome motion.

## How to test

### Engineering budgets

These budgets leave time for presentation and scheduling within the tier's frame
period. They guide optimization; passing them does not replace the moving-frame
measurements below.

| Work per moving frame | Low | Mid | High (optional) | Top |
| --- | --- | --- | --- | --- |
| CPU input, update and submission | 4 ms | 3 ms | 2 ms | 2 ms |
| GPU painting, composition and presentation | 12 ms | 8 ms | 6 ms | 6 ms |

Background refinement must yield to fresh input. Aim for at most one frame of
additional delay when drawing resumes, and require new operations to meet their
normal motion and response targets while refinement is pending. Refinement may
take longer to finish if it preserves that responsiveness. On the low tier,
100–250 ms for ordinary stroke refinement and 250–500 ms for broad composition
damage are efficiency aims, not independent pass conditions. Measure both
completion and interrupted refinement; a fast completion time cannot justify a
long input stall.

Model each workload from its changed pixels, texture reads and writes, filter
taps, and submissions. Compare it with the same kernels and formats measured on
the reference device. Investigate costs above 1.5 times that calibrated estimate.
Peak memory bandwidth alone is not an adequate model for conversion, filtering,
small dispatches, or CPU submission overhead.

### Qualification

**When a target is met:**

- Brushes: at least the target in completed canvas updates per second, with a
  p99 gap between updates of at most two frame budgets.
- Display-paced motion: presented frames per second of at least 95% of the
  target, with p99 intervals of at most two frame budgets (33.3, 22.2 and
  16.7 ms).

**When `origin/main` already misses a target:**

- Measure each affected row against a matched control: `origin/main` at your
  base commit, on the same device, build type, fixture and input.
- A change must not make any affected row worse than its control. Fix every
  regression it causes, such as slower frames, extra stalls or redundant
  rebuilding.
- When the control also misses the target, record both results in the tier
  table and finish the change. Closing a gap that predates your change is
  separate work, never an open condition of your task.

**How to run:**

- Measure release or benchmark builds, warmed up, with at least three gestures
  of 5–10 s each, on the reference device.
- Desktop, Web and Apple use their own harnesses.

[Measuring performance](performance/measuring.md) has the full rules and commands.
Record only before → after, with date and commit, in the tier's table, or in the
[measurement log](performance/log.md) when no row fits.

## Details

| Reference | Contents |
| --- | --- |
| [Measuring performance](performance/measuring.md) | Frame definitions, pass criteria, the soft-target bandwidth rule and benchmark commands |
| [Tier hardware](performance/hardware.md) | SoC, CPU, GPU, registers, tile memory, bandwidth, RAM, display and public benchmark scores, with comparable hardware |
| [Brush classes](performance/brush-classes.md) | Class of each preset and the reason for it |
| [Low tier](performance/low-tier.md), [Mid tier](performance/mid-tier.md), [High tier](performance/high-tier.md) (optional), [Top tier](performance/top-tier.md) | Every operation and brush with its target and newest measurement |
| [Responsiveness](performance/responsiveness.md) | Latency limits for taps, pen-down, undo, selections, launch and open |
| [Known gaps](performance/known-gaps.md) | Failures, unmeasured areas and missing harnesses |
| [Measurement log](performance/log.md) | Dated before → after comparisons for single changes |
