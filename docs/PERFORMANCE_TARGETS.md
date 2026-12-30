# Performance targets

[Technical documentation](README.md)

Capy Canvas guarantees a minimum sustained frame rate for every brush, tool and
movement on three hardware tiers. This page covers the goals, how to test them
and where we stand. The [detailed references](#details) hold the per-operation
tables and hardware specifications.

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
  - Complex: textured or bristle work, such as the Paintbrush, Marker and Spray.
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
Record only before → after, with date and commit, in the tier's table.

## Where we stand

The integrated compositor has moving-stroke measurements on all three
reference tablets (2026-09-29–2026-10-01). Balanced-root, four-page builds are
measured on low and mid tiers:

- TCL G-Pen 1024 px on 12 MP reaches 63.7 fresh updates/s with completion-gap
  p99 below 28.4 ms; this measured stroke meets 60/s. Mid-tier G-Pen at the
  revised 1536 px guarantee reaches 55.6/s on a path that keeps the whole brush
  inside the photo, with completion-gap p99 31.9–33.5 ms; the 90/s and
  22.2 ms criteria remain open. The current
  top-tier G-Pen comparison reaches 87.6/s with completion-gap p99
  31.6–38.8 ms; both targets remain open.
  Other mid-tier simple brushes need measurements at 1536 px; their older
  2048 px results are above the guarantee. Stacked-photo strokes remain below
  their targets.
- Stamp brushes (2026-12-03, `651313565` → `98b04f3e2`, official benchmark)
  meet the low-tier target for Airbrush, Paintbrush and Dual Texture at 1024 px
  and 512 px and Marker at 512 px. They meet the mid-tier target for
  Paintbrush and Dual Texture at both sizes and Marker at 512 px. For example,
  Paintbrush 1024 px went from 5.1 to 68.2 updates/s on Low and from 18.1 to
  123.9 on Mid. Marker 1024 px (29.0 and 53.5/s), Spray and mid-tier
  Airbrush 1536 px (82.6/s) still miss. Pen-up settle is longer on most rows.
  See the [Low](performance/low-tier.md#stamp-brushes) and
  [Mid](performance/mid-tier.md#stamp-brushes) profiles.
- Imported Procreate brushes (2026-12-16): Montezuma and Ringaroona meet the rate
  on every tier. Brushes that mix with the paint under them miss it at 512 px on
  Mid and Top, where De Anza reaches 56.3 and 66.9/s. Anemone 1024 px misses on
  Low at 49.5/s, and Snow Daisy misses on every tier. Molesworth 256 px, which has
  a long end taper, misses on Mid at 37.2/s and on Top at 118.5/s. See the
  [Low](performance/low-tier.md#imported-procreate-brushes),
  [Mid](performance/mid-tier.md#imported-procreate-brushes) and
  [Top](performance/top-tier.md#imported-procreate-brushes) profiles.
- Clone, Healing and Spot Healing at 512 px reach 114–120 fresh updates/s on
  the mid tier and 185–192 on the top tier. Their completion gaps meet the
  moving-stroke criterion. Bounded Healing finalization keeps navigation input
  queue p95 at 14–21 ms on the low and mid tablets; dependent painting waits
  for publication. See [responsiveness](performance/responsiveness.md) for
  maximum delays, tool actions and the remaining ordinary-stroke latency misses.
- With Navigator open, retained previews raise low-tier Free resize from 73.28
  to 150.69 fresh completed updates/s and Distort from 64.52 to 133.97/s.
  Both retain approximately 59.4 screen presents/s on the 60 Hz panel.
  Two-photo composed transforms and eight-layer strokes remain below 60 Hz. The
  [matched comparison](performance/low-tier.md#current-drag-comparison) records
  completion gaps, presentation-accounting limits and the composed-case outlier.
- The XP-Pen 6 GB memory journey completes 24 MP Frequency Separation around
  2.0 GiB peak PSS, with more than 1 GiB available. Its roughly 10-second
  completion time remains above the 2–5-second engineering aim.
- Retained-map Liquify at 512 px, deforming the Photo layer itself, reaches
  18.11–34.84 fresh updates/s on Low, 31.12–55.95 on Mid,
  and 134.58–172.79 on Top. Low and Mid miss rate and gap limits. Top meets
  the rate in every mode; Reconstruct also meets the gap limit, while the other
  seven modes do not. See the [Low](performance/low-tier.md#retained-map-liquify),
  [Mid](performance/mid-tier.md#retained-map-liquify) and
  [Top](performance/top-tier.md#retained-map-liquify) profiles.
- Galaxy Note 10 phone chrome with liquid-glass edge rails, portrait, light,
  12 MP photo at Fit, three trials, fps / worst p99 ms, main → rails: pan
  59.70/16.85 → 59.65/16.90, pinch in 59.64/16.80 → 59.72/16.81, pinch out
  59.76/16.79 → 59.77/16.88, Size rail drag 59.77/16.89 → 59.80/16.80. Swap
  sides, drawers and menus hold 60 fps apart from single slow trials that also
  occur on main. The Strength rail drag misses on both builds (about 45 fps,
  50 ms p99). Landscape, dark and Transparency Off are not measured.
- Superellipse corners (2026-12-21, `536e05e82b` → `16b2e66952`, three mirrored
  fresh-launch passes): UI and glass shaders draw corners with a polynomial
  instead of `pow`. Displayed fps, main → branch: MovinkPad 11 pen
  90.42 → 90.48, pan 55.53 → 55.65, toolbar hover 89.04 → 88.97; Galaxy Note 10
  pen 60.19 → 60.24, pan 59.24 → 59.18, hover 62.23 → 62.29; RubensTab T8,
  standing in for the reserved TCL, pen 60.41 → 60.36, pan 59.57 → 59.56, hover
  59.96 → 59.83. Menu open and close latency held on all three; the T8
  presented 15 → 17 frames for it. A six-pass Note 10 pen rerun gave main and
  the branch five 33 ms gaps each. MovinkPad pan misses 90 fps on both builds.
  The switch to `n = 3` changes only the polynomial's constants.
- Held stamp taper previews (2026-12-21, `fb1333face` → `2475a6f819`, landed
  `7698aaba62`; RubensTab T8 standing in for the TCL): held Airbrush 1024 px
  54.2 → 54.9 fresh/s, median p99 39.3 → 39.0 ms. Eraser, Soft Eraser, Smarden
  and Spray Can rates held; Soft Eraser flick p99 27.3 → 35.2 ms from one block.
  Airbrush and Smarden still miss rate and gap. Hard Eraser's held edge stays
  scalloped until it settles or lifts.
- Live wet edge on stamps (2026-12-25, on `269b50df27`; TB336FU standing in for
  the TCL, 300 px): hard round with a 40% edge 48.5 → 81.7 fresh/s, pen lag p95
  117 → 44 ms; Tea Gouache Wash 72.7 → 72.8 fresh/s, 42 → 48 ms.
- Blenders on mixing stamps (2026-12-25, `a69ff71e91` → `b283c4e150`; TB336FU
  standing in for the TCL, 300 px fresh/s): Wet Blender 31.1 → 70.6, Color Mixer
  38.1 → 70.7, Split Pickup 51.2 → 73.7. Worst median gap p99 86.8 → 27.2 ms.
- Painterly Blender (2026-12-25, `39a3fc05e3` → `f42e0cd614`; tier photo at
  Fit, fresh/s): TCL 220/512 px 19.6/2.6 → 23.5/3.6, MovinkPad 11 44.0/7.7 →
  47.6/9.9, MovinkPad Pro 14 119/69.5 → 119/96.6. 512 px gap p99 809 → 578,
  272 → 186 and 34.8 → 25.7 ms, still misses.
- Picture drops in the sprays (2026-12-26, against `01dc61bcc7`; TB336FU standing
  in for the TCL, updates/s at Fit): Spray 60 px 97.1 → 102.9, 512 px 31.3 → 33.1,
  1024 px 36.3 → 31.9 with one usable run after; Toothbrush Spray 512 px 84.6 →
  81.5. Gap p99 holds at 60 and 512 px. Spray 512 px stays a shared miss, and
  1024 px misses by more than before.
- Gentler fade on round tips (2026-12-26, `36b47af65e` → `01dc61bcc7`; RubensTab
  T8 standing in for the TCL, six mirrored passes, updates/s at Fit): Soft Eraser
  1024 px 42.4 → 42.5, Airbrush 1024 px 56.6 → 55.5 (55.2–57.1 and 54.1–58.1),
  512 px 60.0 → 60.3. Gap p99, first ink and lift hold. Soft Eraser and Airbrush
  1024 px stay shared misses.
- New and improved stamp brushes (2026-12-27, before → after on `9ca2d30bdc`; TB336FU
  standing in for the TCL, 512 px at Fit, updates/s): 23 of the 25 new brushes
  reach 67–111; Granulating Wash 54.2 and Flaky Spray 55.0 miss. Oil Paint
  55.5 → 58.0, Gouache 48.4 → 50.3, Oil Stick 45.0 → 56.4 and Soft Layered
  Gouache 54.5 → 71.8 gain. Second tips take Painting Knife 100.2 → 56.7, Pastel
  Stipple 92.4 → 57.7 and Paper Towel 76.9 → 59.9 below the rate, and Acrylic Fan
  105.8 → 66.3 stays above it.
- Stamps farther apart in four brushes (2026-12-27, before → after on `f10139da0e`,
  measured with the sharper squashed tips; TB336FU standing in for the TCL, 512 px
  at Fit, updates/s, some repeats with late input): Painting Knife 52.6 → 70.3 and
  Paper Towel 58.5 → 60.2 reach the rate; Granulating Wash 55.2 → 57.0 and Flaky
  Spray 57.3 → 59.1 still miss it. GPU time per update falls by 4 to 26%.
- Six brushes reworked (2026-12-27, before → after on `43c58e0d24`; TB336FU
  standing in for the TCL, photo at Fit, updates/s, some repeats with late input):
  512 px Sea Sponge 93.5 → 90.0, Toothbrush Spray 86.4 → 87.5, Dragged Charcoal
  66.4 → 73.3, Thick Oil Paint 51.5 → 52.3, Brightling 49.3 → 51.5 and Granulating
  Wash 51.8 → 54.8; the last three stay shared misses. 1024 px Sea Sponge 48.1 → 53.8,
  Toothbrush Spray 38.1 → 39.7 and Dragged Charcoal 23.8 → 28.3 miss as before.
- True stamps ahead of the pen (2026-12-28, `900063984f` → `ea0f46b2c5`; TB336FU
  standing in for the TCL, photo at Fit, strokes with input on time only): the
  preview shows each stamp at its full size and place, not at 75% size drawn
  toward the pen. 1024 px Airbrush 58.1 → 51.7 paint frames/s, GPU time 15.7 → 18.0 ms per
  frame, stamp due to shown 55 → 63 ms median; Broad Charcoal 70.2 → 63.8, 13.0 →
  14.4 ms and 43 → 51 ms. Airbrush misses by more than before. 512 px Broad
  Charcoal, Airbrush, Rake and Oil Paint hold. Pastel Stipple 512 px goes from
  58.2 to 17.5 paint frames/s because the preview no longer redraws a stamp that
  is never painted; due to shown is 80 → 90 ms with one usable stroke after.
- Ink without anti-aliasing (2026-12-28, `b5f07f2981` → this change; TB336FU standing
  in for the TCL, photo at Fit, two rounds, strokes with input on time only, updates/s):
  with anti-aliasing on, G-Pen 32 px 119.2 → 116.9, 512 px 110.0 → 108.3, 1024 px
  88.6 → 90.8, Eraser 512 px 109.3 → 107.2, 1024 px 86.4 → 85.7, Brush Pen 512 px
  94.4 → 94.1, Broad Charcoal 512 px 96.1 → 96.2. With it off, G-Pen 120.0, 109.0 and
  88.4, Eraser 113.1 and 88.8. All stay above 60/s and within the spread between runs.
- One color across the tip (2026-12-30, mixing in parts of the tip → one mixed color
  with stamps painted in pairs from 256 px; TB336FU standing in for the TCL, photo at
  Fit, updates/s, then due to GPU done as median and p95 in ms): 512 px Oil Paint
  83.6 → 91.0, 33 → 38, 59 → 50; Gouache 88.6 → 100.0, 32 → 35, 50 → 46; Painting
  Knife 80.5 → 80.7, 48 → 48, 68 → 70. 300 px Oil Paint 89.6 → 97.4, 41 → 35, 60 → 46.
  Built-in brushes don't use it.
- Scattered stamps without prediction (2026-12-29, `77f7b496ab` → this change; TB336FU
  standing in for the TCL, photo at Fit, two rounds, updates/s): 512 px Spray 78.4 → 78.4
  and Leafield 96.5 → 87.7, 64 px Charcoal Dust 95.2 → 90.5, control Airbrush 512 px
  95.3 → 94.4. 512 px Pastel Stipple 17.1 → 9.2 and Charcoal Dust 14.7 → 10.0 because
  pictures of stamps that were never painted are gone; both miss as before. Due to GPU
  done, median: Leafield 36.5 → 27.8 ms, 64 px Charcoal Dust 37.5 → 29.6 ms. On the
  TCL 9491G no stamp moves after the start of a stroke (before: 16 frames in three
  Pastel Stipple strokes, 22 in one of Charcoal Dust).
- Stroke at the top of Brush Settings painted by the canvas passes (2026-12-29,
  `77f7b496ab` → this change, TB336FU, two rounds): interface frames/s while
  Strength is dragged: Dry Script 40.7 → 67.7, Rake 34.1 → 72.6,
  Dry Flat 40.8 → 75.4, Airbrush 50.0 → 72.5. Mixing brushes keep the old route:
  Painting Knife 72.7 and Oil Paint 56.0, which misses 60.
- Mixing brush strokes at the top of Brush Settings painted by the canvas passes
  and paced by GPU time (2026-12-30, `28b08c1b7c` → this change; TB336FU
  standing in for the TCL, one round O N N O): interface frames/s while the
  slider moves and final strip time after release in ms: Oil Paint Strength
  58.7 → 64.5, 497 → 326 ms; Oil Paint Spacing 61.3 → 64.5, 548 → 277 ms;
  Painting Knife Strength 69.8 → 69.8, 321 → 309 ms; Gouache Strength
  62.1 → 65.3, 291 → 260 ms; Dry Flat Strength 72.6 → 67.4, 150 → 121 ms. All
  five rows hold 60 fps and finish sooner; Gouache updates the strip fewer times
  while moving (1.8 → 0.8/s), which is accepted.
- First stamp kept on screen while the pen rests (2026-12-29, `d9ad472952` → this
  change). TCL 9491G, 2560 × 1440, pen held for 600 ms, three clips each, frames
  without the stamp after it was first shown: 512 px Pastel Stipple 4 → 0, 300 px
  Charcoal Dust 4 → 0, 2000 px Spatter 8 → 0, 1500 px Airbrush 0 → 0. TB336FU, photo
  at Fit, old, new, new, old, updates/s: 512 px Spray 75.9 → 77.8, 1024 px Airbrush
  53.9 → 52.5. Counting runs with late input: 512 px Pastel Stipple 5.3–6.1 → 5.6–6.1,
  Charcoal Dust 9.1–9.3 → 7.9–8.9, Oil Paint 60.9–64.6 → 59.5–62.9.
- Layer masks painted by the kernel that paints layers (2026-12-29, `488eefaa32` → this
  change; TB336FU standing in for the TCL). On the mask of a 4 MP drawing at Fit, two
  runs each, updates/s: G-Pen 32 px 117.3 → 117.9, 512 px 15.6 → 45.7, 1024 px at most
  5.4 → 18.7; Pencil 64 px 102.6 → 118.4; Eraser 512 px 17.2 → 45.7; Block Eraser
  512 px 1.4 → 46.5. Large sizes still miss 60, from further away before. Strokes on
  the paint layer keep 88 canvas frames/s. Five fast strokes on the mask of a 12 MP
  photo, three runs, peak memory: G-Pen 512 px 0.95–1.32 → 0.79–0.86 GB, 1024 px
  1.72–1.99 → 0.89–0.92 GB; least memory left on the tablet at 1024 px 100–170 →
  490–580 MB. Canvas frames/s there: 29–35 → 87–88 and below 1 → 36.
- Fine dust under the crumbs of Charcoal Dust (2026-12-27, before → after on
  `9ca2d30bdc`; TB336FU standing in for the TCL, photo at Fit, updates/s, one run
  each): 512 px 78.4 → 25.2. The new version reaches 93.8 at 64 px but only 33.5 at
  256 px, so it misses the target at large sizes. The owner accepted that.
- Sharper squashed tips (2026-12-27, before → after on `9ca2d30bdc`; SM-T878U,
  photo at Fit, updates/s): Chisel Marker 512 px 74.4 → 75.6, 768 px 39.2 → 40.7,
  1024 px 25.5 → 25.8; Paint Marker Chisel 1024 px 92.4 → 93.3; Slaidburn 512 px
  52.0 → 51.2. TB336FU standing in for the TCL, one round each with some late
  input: Chisel Marker 512 px 78.7 → 90.8, Paint Marker Chisel 512 px 98.1 → 94.4.
- Still guides and handles on screen (2026-12-25, `3412811b42` → `781eeee886`;
  TB336FU standing in for the TCL, 12 MP at Fit): GPU time with a Symmetry guide,
  G-Pen 32 px 3.8 → 2.6 ms per frame and Round Watercolor 13.0 → 11.7 ms, the
  same as without a guide.
- Wet stamp mixing (2026-12-21, `5451060b4f` → `945b4a13cc`, landed
  `89aa3af62f`, TCL): Oil Paint 110/512 px held 16.7/3.8 fresh/s and Bristle Dab
  82/512 px held 6.2/1.0 on bare paint and wet crossings, all shared misses. Wet
  crossings add 5–13 ms to p99, the cost of picking up wet colour: worst p99
  66.1 → 75.2 ms for Oil Paint and 175.6 → 188.8 ms for Bristle Dab.
- Partial-opacity dry relief previews (2026-12-21, `7d521e47dd` → `2284d25443`,
  landed `2bdcb7cf83`; RubensTab T8 standing in for the TCL): Crayon 1024 px
  7.2–8.8 → 19.9–21.4 fresh/s, median p99 116.4–208.8 → 67.3–70.2 ms.
  Crayon 28 px held about 60 fresh/s. Pencil and Pastel Block 1024 px held; all
  three large brushes still miss.
- Brush library slice 2 (2026-12-21, `fb1333face` → `8e3195f031`, landed
  `629859dd29`, TCL 1024 px fresh/s): G-Pen 61.4 → 61.2, Wet Ink 44.3 → 56.7,
  Blotty Pen #33 → Blotty Ink #139 29.2 → 63.2, Dry Chisel Marker 3.4 → 24.0,
  Turnip Pen 61.6 → 68.1 (44 px 160.5 → 157.8). Wet Ink still misses rate and
  gap, Blotty Ink gap. Permanent Fine Marker #130 reaches 20.2, a miss it shares
  with the stock darkening marker.
- Held previews under frame pacing (2026-12-22, `f6a560c0a4` → `29aa913cc0`,
  landed `18f2ab69fc`; RubensTab T8 standing in for the TCL): Airbrush 1024 px
  slow/held 54.6/54.2 → 57.3/58.2 fresh/s, median p99 39.2/38.9 → 24.6/26.0 ms,
  rate still a miss. Slow p99 Eraser 180 px 28.6 → 22.7 ms, Soft Eraser 200 px
  31.2 → 22.1 ms; held Smarden 90 px 36.7 → 24.6 ms. Spray Can held. Web Hard
  Eraser mouse frames with no live preview 6/109 → 0/167.
- 4H Drafting #140 (2026-12-22, `629859dd29` → `fc4e1d3da2`, landed
  `59fc477703`; Lenovo Idea Tab at 90 Hz standing in for the TCL): against
  Mechanical Pencil #79, 6 px held 120.0 → 120.0 fresh/s, and a same-build
  recheck found lift times equal. At 1024 px slow/held 20.0/22.0 → 17.5/18.7
  fresh/s, p99 77.8/72.5 → 81.8/79.0 ms, both brushes missing; the 13–15% is
  grouped partial opacity, which keeps 4H's light line.
- Darkening and edged contact previews (2026-12-22, `1ab8ea751b` → `5cb550816e`,
  landed `2d70393692`; RubensTab T8 standing in for the TCL): 1024 px slow/held
  fresh/s Flooded Reed Pen #129 7.5/7.5 → 46.7/45.7, p99 207/206 → 54/55 ms,
  lift 722 → 257 ms; Permanent Fine Marker #130 13.5/13.4 → 37.2/36.6; Dry
  Chisel Marker #113 18.6/18.5 → 42.7/42.5. All three still miss the gap target.
  Flooded Reed Pen at its 17.5 px default and Turnip Pen 1024 px held.
- Overview pair release (2026-12-22, landed `aa76ac3172`, TCL): motion,
  `f99f6cac49` → `8e58e8d28d`, pan 59.20 → 59.20 fps, zoom to 1:1 57.28 → 57.37,
  zoom to fit 56.70 on both (a shared miss). Rebased, `1278abf9b5` →
  `e10a585b2d`, a five-layer pencil stroke's commit frame took 34.7 → 31.0 ms of
  renderer time and its last ink finished 88.2 → 82.0 ms after lift. Overview
  pairs no longer outlive a settled view.
- Repeated previews (2026-12-22, `138cefd4b4` → `738a1f45c4`, TCL and MovinkPad
  11): Pencil 36 px resting 5 s submits 600 → 10 and 600 → 9 canvas frames, GPU
  406 → 15 and 311 → 13 ms. Pen and pan fps hold. Slow Pencil 36/1024 px and
  Mechanical Pencil read 6–12% fewer fresh/s and TCL Pencil 1024 px p99 40.9 →
  120.9 ms, because the slow gesture's creep to a stop no longer redraws an
  unchanged preview; over its first 5.2 s all three hold within 1.2%. Shared
  misses: pan on both, G-Pen and Pencil 1024 px, Oil Paint 110 px.
- Refused display work and overview reuse (2026-12-23, `25320c937d` →
  `9da35ad1fb`, three mirrored passes, median fps / worst p99 ms). MovinkPad 11
  photo pinch in 79.87/22.41 → 83.88/22.34, pinch out 86.88/22.30 → 86.89/11.54,
  pan 88.56 on both. TCL photo pan 59.20 → 59.37, pinch in 55.36 → 55.53, pinch
  out 57.03/33.38 → 56.87/33.43: one frame in 342, which main also read in one
  pass. Default-canvas pinches hold on both and miss on both (MovinkPad 51.20,
  TCL 35.35 out). Every MovinkPad default pinch out loses 90–120 ms on both
  builds soon after it starts, while the app recreates its swapchain.

The tier tables identify the exact frozen builds and measurement conditions.
Exact GPU bounds queries on the top-tier 61 MP canvas take 95–135 ms for a
transform target and 120–215 ms for visible content. They run asynchronously and
cache results. These [query measurements](performance/top-tier.md#exact-content-bounds)
do not qualify command response or moving-frame rates, and do not establish a
hardware-limit waiver.
Other brush, navigation, transform and UI rows retain their previous measurements
or remain unmeasured; improvements above do not qualify them. Exact refinement,
startup and host presentation still need their complete qualification matrices.

[Known gaps](performance/known-gaps.md) lists the details and open measurements.

## Details

| Reference | Contents |
| --- | --- |
| [Measuring performance](performance/measuring.md) | Frame definitions, pass criteria, the soft-target bandwidth rule and benchmark commands |
| [Tier hardware](performance/hardware.md) | SoC, CPU, GPU, registers, tile memory, bandwidth, RAM, display and public benchmark scores, with comparable hardware |
| [Brush classes](performance/brush-classes.md) | Class of each preset and the reason for it |
| [Low tier](performance/low-tier.md), [Mid tier](performance/mid-tier.md), [High tier](performance/high-tier.md) (optional), [Top tier](performance/top-tier.md) | Every operation and brush with its target and newest measurement |
| [Responsiveness](performance/responsiveness.md) | Latency limits for taps, pen-down, undo, selections, launch and open |
| [Known gaps](performance/known-gaps.md) | Failures, unmeasured areas and missing harnesses |
