# Mid tier: 90 fps on 24 MP

[Performance targets](../PERFORMANCE_TARGETS.md)

Reference: Wacom MovinkPad 11 (DTHA116) with a 1440 × 2200, 90 Hz panel. The
canvas is 6000 × 4000.

- Every row targets **90 fps** unless marked soft.
- **Earlier rows marked 60 Hz do not qualify.** The default display mode is
  60 Hz, and the firmware pins every app to 60 Hz (display policy render range
  60–60) unless the app is switched on in Settings › Display › Adaptive
  (`com.android.settings/.display.AdaptiveAPPRefreshRateActivity`), whose list
  enables only Clip Studio, ibisPaint X and Wacom's apps. The app's
  `Surface.setFrameRate(90)` reaches SurfaceFlinger but lies outside that range,
  and setting `peak_refresh_rate` or turning off `setting.adaptive_refresh.enabled`
  does not lift it. With the test app switched on, the panel runs at 90 Hz.
  Switch on your own application ID there before measuring a 90 Hz row, and
  switch it off afterwards. Installing the app again or running
  `adb shell am force-stop` switches it off; instrumentation startup also resets
  it. Enable Adaptive after benchmark setup at its ready/go barrier, and check
  the panel mode before measuring.
- **Until it presents at 90 Hz, no display-paced row can pass.** Renderer rates
  above 90 show that the rendering has headroom.
- **Huion Kamvas Pad 12 proxy rows.** Rows marked "Huion" come from the Huion
  Kamvas Pad 12: a MediaTek MT8391 with the same Mali-G57 MC2 GPU and a 90 Hz
  panel. Use them only until the MovinkPad 11 is measured.

## Stamp brushes

Measured 2026-12-03 against `651313565`, the build before the stamp engine:
benchmark APKs in AB/BA pairs, candidate `98b04f3e2`. Official brush benchmark at
an Adaptive 90 Hz verified before every arm: 24 MP photo at Fit under an empty
paint layer, Perceptual, default workspace, three 10 s ellipse strokes per arm,
thermal status 0. Medians of three pairs; G-Pen has eight.

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Pen-up settle ms |
| --- | ---: | ---: | ---: | ---: |
| G-Pen 1536 px | 33.6 → 33.4 | 43.2 → 42.9 | 33.6 → 33.4 | 214 → 212 |
| Airbrush 1536 px | 20.6 → 82.6 | 62.2 → 18.2 | 20.6 → 82.6 | 231 → 418 |
| Paintbrush 1024 px | 18.1 → 123.9 | 86.3 → 13.1 | 18.1 → 123.2 | 238 → 461 |
| Paintbrush 512 px | 67.6 → 236.2 | 21.3 → 6.8 | 67.6 → 197.6 | 144 → 355 |
| Marker 1024 px | 17.5 → 53.5 | 81.7 → 24.3 | 17.5 → 53.5 | 263 → 530 |
| Marker 512 px | 64.2 → 139.2 | 22.0 → 9.4 | 64.2 → 138.5 | 161 → 337 |
| Spray 1024 px | 35.6 → 79.5 | 70.4 → 32.3 | 35.6 → 79.0 | 457 → 940 |
| Spray 512 px | 24.6 → 66.1 | 77.5 → 29.4 | 24.6 → 66.0 | 418 → 983 |
| Dual Texture 1024 px | 15.0 → 126.3 | 83.7 → 12.6 | 15.0 → 125.2 | 282 → 403 |
| Dual Texture 512 px | 71.0 → 237.1 | 18.9 → 6.7 | 71.0 → 197.2 | 154 → 315 |

The candidate meets the target for Paintbrush, Dual Texture and Marker 512 px.
- Airbrush 1536 px misses the rate by 7/s with no single bottleneck.
- Marker 1024 px is bound by GPU composition and presentation waits.
- Spray misses through intermittent present stalls.
- G-Pen misses on both builds.
- Pen-up settle is 120–560 ms longer on every stamp row; it delays no moving
  frame.

### Imported Procreate brushes

Measured 2026-12-16 against `7b76fde28`, before imported brushes took the ordered
stroke path: 24 MP photo under an empty paint layer, Adaptive 90 Hz,
XP-Pen Magic Note Pad, three six-second strokes per block, thermal status 0.
Medians of two blocks per build, p99 the worst stroke.
Montezuma and Snow Daisy were measured before the last two shader changes.

| Row | Fresh input updates/s, control → candidate | Fresh input p99 gap ms | Pen-up settle ms |
| --- | ---: | ---: | ---: |
| Anemone 1536 px | 68.3 → 69.7 | 24.0 → 27.0 | 461 → 316 |
| De Anza 323 px | 169.3 → 106.1 | 15.3 → 21.8 | 152 → 157 |
| De Anza 512 px | 152.8 → 56.3 | 20.4 → 28.3 | 173 → 161 |
| Ringaroona 1536 px | 56.7 → 125.4 | 33.3 → 29.6 | 693 → 174 |
| Montezuma 1024 px | 24.8 → 106.7 | 66.2 → 23.1 | 530 → 202 |
| Snow Daisy 1024 px | 37.7 → 24.3 | 32.5 → 59.6 | 391 → 477 |

- De Anza 512 px misses the rate. De Anza mixes each dab with the paint under it,
  as 24 of Procreate's 180 stock brushes do; before, it drew without mixing.
- Anemone and Snow Daisy miss on both builds. Snow Daisy is slower now.
- Ringaroona and Montezuma meet the rate and miss the p99 gap.
- De Anza's first stroke takes 0.54 s on a fresh install when drawn 1 s after
  choosing the brush, and 21 ms or less after 20 s or a restart.

Tapers as the brush file stores them, against the same build without them, same
scene and contacts. Molesworth leaves out the first stroke after an install,
which waits 13 s for its shaders on both builds.

| Row | Fresh input updates/s, before → after | Fresh input p99 gap ms |
| --- | ---: | ---: |
| Anemone 1536 px | 70.2 → 70.0 | 28.4 → 29.1 |
| Eddystone 256 px | 122.9 → 101.9 | 28.1 → 29.9 |
| Molesworth 256 px | 54.5 → 37.2 | 62.6 → 102.0 |
| Peregrine 6 px | 165.5 → 164.4 | 16.8 → 14.9 |

- A long end taper is drawn again with each new sample, which is what Eddystone
  and Molesworth pay for. Molesworth and Anemone miss the rate on both builds,
  and Eddystone the p99 gap.

### Wet stamp brushes

Measured 2026-12-17 on the XP-Pen Magic Note Pad, the stamp engine of `8c17b1e35`
→ the current one with the same brushes: a photo at 25%, four-second pen strokes at
8,000 canvas px/s, two contacts per build, thermal status 0. Lag runs from a pen
sample to the GPU finishing its paint.

| Row | Fresh input updates/s, before → after | Fresh input p99 gap ms | Median lag ms |
| --- | ---: | ---: | ---: |
| Oil Paint | 144.1 → 155.5 | 19.2 → 16.5 | 21.1 → 19.5 |
| Acrylic Round | 131.0 → 151.5 | 19.3 → 18.5 | 23.1 → 20.1 |
| Spott | 122.2 → 134.1 | 16.6 → 19.9 | 29.0 → 23.4 |
| Textured Blender | 112.5 → 125.1 | 28.5 → 23.1 | 25.7 → 24.1 |
| G-Pen | 153.4 → 156.2 | 14.4 → 14.4 | 16.4 → 16.1 |

- At 512 px the GPU is full on both builds and paint falls behind. After ten
  seconds Oil Paint lags 1.00 → 0.73 s and Painting Knife 2.03 → 1.94 s.
- Skipping the tiles a tip image can't reach (same day, `96f6f0d74a` → the next
  commit, ten-second strokes at 512 px): after ten seconds Oil Paint lags
  1.03 → 0.12 s and Painting Knife 2.16 → 0.72 s. Median GPU paint per frame
  goes 70.3 → 25.9 ms and 84.3 → 67.8 ms. Painting Knife still falls behind.
- Carrying one pixel at a time through the deposit step (same day,
  `4200925576` → the next commit, ten-second strokes at 512 px): after ten
  seconds Oil Paint lags 0.13 → 0.07 s and Painting Knife 0.77 → 0.10 s, and
  neither falls further behind. Median GPU paint per frame goes 25.8 → 9.4 ms
  and 67.3 → 14.7 ms; deposit time per group of three dabs drops 30–32%.

## Stroke patches at 100%

Measured 2026-11-18 against `b8f470bb4`: benchmark APKs in ABBA order, candidate
`a0770fba1`, panel at 90 Hz. Each row has six five-second strokes per build
(Pencil 30 px: twelve) on the tier's 24 MP photo under an empty paint layer,
default workspace, factory density and thermal status 0.

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms |
| --- | ---: | ---: | ---: | ---: |
| Pencil 30 px, 100% | 276.47 → 295.65 | 5.86 → 5.14 | 195.48 → 195.80 | 9.37 → 8.54 |
| G-Pen 30 px, 100% | 274.04 → 272.08 | 6.20 → 5.71 | 195.08 → 195.04 | 9.61 → 9.13 |
| Paintbrush 60 px, 100% | 222.50 → 241.54 | 7.50 → 6.37 | 191.33 → 195.38 | 10.06 → 9.94 |
| Pencil 1536 px, Fit | 29.75 → 29.94 | 45.97 → 44.76 | 29.75 → 29.94 | 45.97 → 44.76 |

On both builds some strokes, mostly the first of a launch, complete about 16%
fewer updates: about 233 against 277 updates/s on control and 249 against 297
on the candidate. Three of the six candidate G-Pen strokes are among them. Both
builds miss the 90 updates/s target at 1536 px; a stroke below 50% zoom is not
patched.

### Brush records

Measured 2026-11-21 against `8d93dd1e9`: benchmark APKs in ABBA order, candidate
`0f5b4fc72`. Each row has six five-second strokes per build at 100% on the 12 MP
photo, not this tier's 24 MP canvas, under an empty paint layer, default
workspace, factory density and thermal status 0. The panel ran at 90 Hz.

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms | Composed texels per frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Clone Stamp 512 px | 70.52 → 102.62 | 18.18 → 14.25 | 70.52 → 102.62 | 18.18 → 14.25 | 1,179,648 → 608,881 |
| Liquify Push 512 px | 36.75 → 36.63 | 68.62 → 58.95 | 36.75 → 36.63 | 68.62 → 58.95 | 1,179,648 → 1,572,864 |
| Wet-edged G-Pen 1024 px | 28.95 → 28.83 | 41.42 → 41.24 | 28.95 → 28.83 | 41.42 → 41.24 | 2,284,976 → 2,281,062 |
| Soft Blender 512 px | 47.59 → 47.45 | 28.35 → 28.86 | 47.59 → 47.45 | 28.35 → 28.86 | 1,179,648 → 1,179,648 |

Clone Stamp holds the target on the candidate. Liquify Push, the wet-edged
G-Pen and Soft Blender miss it on both builds: their stroke frames compose
whole cells. Liquify's texel medians come from one trace per build; its means
are 1,370,795 → 1,387,240.

### Blender predictions

Measured 2026-11-21 against `965dded42`: benchmark APKs in ABBA order, candidate
`b71f225d6`, which prepares the neighbours of every page a blender's prediction
writes. Each row has six five-second strokes per build with a 512 px brush on
the 12 MP photo under an empty paint layer, default workspace, factory density
and thermal status 0. The canvas is the low tier's, not this tier's 24 MP
canvas; the panel ran at 90 Hz.

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms |
| --- | ---: | ---: | ---: | ---: |
| Dither Blender, 100% | 60.98 → 61.37 | 30.70 → 30.17 | 60.98 → 61.37 | 30.70 → 30.17 |
| Scatter Blender, 100% | 65.33 → 65.65 | 28.93 → 28.66 | 65.33 → 65.65 | 28.93 → 28.66 |

Both blenders miss the target on both builds: their stroke frames compose whole
cells.

## Brush taper

Measured 2026-11-23 on the 12 MP photo, G-Pen, benchmark APKs in ABBA order, three
five-second gestures per arm, thermal status 0. Taper Off against its `origin/main`
merge base: G-Pen 18 px 300.23 → 302.04 updates/s, Lifts 18 px 242.62 → 244.50.
Taper Off → Fixed on `a83b9c823`:

| Row | Held end | Completed updates/s | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms |
| --- | --- | ---: | ---: | ---: | ---: |
| G-Pen 18 px, speed 1, 10 widths | 180 px | 304.32 → 288.03 | 5.09 → 5.63 | 197.44 → 197.01 | 8.51 → 9.03 |
| G-Pen 30 px constant, 10 widths | 300 px | 302.17 → 274.84 | 5.54 → 6.10 | 196.40 → 196.71 | 8.48 → 9.59 |
| G-Pen 100 px slow, 3 widths | 300 px | 292.40 → 266.03 | 4.71 → 5.39 | 196.46 → 195.53 | 8.27 → 9.27 |
| G-Pen 100 px slow, 10 widths | 1000 px | 290.94 → 223.59 | 4.84 → 6.71 | 196.10 → 181.92 | 8.43 → 8.74 |
| Lifts 18 px, 10 widths | 180 px | 246.72 → 228.28 | 19.19 → 16.62 | 146.83 → 143.54 | 63.08 → 62.62 |
| Lifts 100 px, 10 widths | 1000 px | 224.97 → 171.88 | 19.66 → 31.30 | 140.44 → 126.77 | 66.84 → 67.49 |

After ten retained 256 px strokes, idle native heap is 8 MiB below Off and flat.

Pen-up landing on the saved stroke, measured 2026-11-25 on the 24 MP canvas in
lifts mode, ABBA, six five-second gestures per arm, `ec3b77811` → candidate:

| Row | Completed updates/s | Completed p99 gap ms | Fresh input updates/s | Next contact first submit p50 ms |
| --- | ---: | ---: | ---: | ---: |
| G-Pen 18 px, 10 widths | 224.29 → 224.78 | 16.51 → 16.40 | 152.58 → 152.17 | 26.49 → 25.87 |
| G-Pen 100 px, 10 widths | 188.12 → 189.46 | 30.66 → 31.80 | 138.85 → 138.84 | 26.67 → 26.67 |
| G-Pen 18 px, Off | 238.41 → 237.31 | 18.39 → 18.48 | 153.36 → 153.14 | 25.01 → 24.92 |
| Blotty Pen 46 px, Proportional 25 % | 141.20 → 147.23 | 27.20 → 30.35 | 118.91 → 122.18 | 30.28 → 25.98 |

Blotty Pen's longest gap ends at publication on both builds, and publication
costs the same (13.5 ms CPU, 18.1 ms GPU paint). Landing frames draw one preview
instead of two (GPU 10.4 → 5.9 ms) and finish earlier, so every frame completes
no later than on the control. Both builds miss the gap target in the 100 px and
Blotty Pen rows.

### Pencils, pastels and Paint

Measured 2026-11-30 on the 24 MP photo at Fit, benchmark APKs in ABBA order, three
five-second gestures per arm and six for repeated rows, thermal status 0. Control
`bdf4c04cc` with Taper Off; candidate `39f2a4cba` with Fixed, 5 widths, pointiness
0.5, the Auto taper for finger and mouse lines:

| Row | Completed updates/s | Completed p99 gap ms | Fresh input updates/s |
| --- | ---: | ---: | ---: |
| Pencil 14 px | 261.13 → 244.42 | 6.91 → 7.17 | 197.44 → 195.90 |
| Pencil 14 px, Lifts | 201.91 → 188.40 | 15.02 → 20.26 | 151.91 → 146.09 |
| Shading pencil 37 px | 260.10 → 248.31 | 6.47 → 7.85 | 197.98 → 196.77 |
| Shading pencil 37 px, Lifts | 204.47 → 193.84 | 15.36 → 15.72 | 151.55 → 150.32 |
| Pastel block 33 px | 258.52 → 245.46 | 6.83 → 7.39 | 196.79 → 196.77 |
| Pastel block 33 px, Lifts | 204.84 → 190.26 | 15.16 → 17.60 | 149.79 → 146.78 |
| Charcoal 24 px | 263.24 → 256.10 | 6.74 → 6.94 | 197.98 → 198.00 |
| Charcoal 24 px, Lifts | 208.56 → 198.67 | 14.61 → 16.23 | 153.48 → 149.00 |
| Paintbrush 92 px | 146.95 → 161.28 | 10.33 → 9.54 | 146.15 → 159.29 |
| Paintbrush 92 px, Lifts | 125.11 → 118.71 | 19.73 → 31.11 | 106.59 → 100.85 |
| Transparent glaze 100 px | 150.33 → 152.98 | 10.04 → 9.42 | 149.33 → 151.59 |
| Transparent glaze 100 px, Lifts | 121.68 → 110.39 | 22.29 → 32.33 | 103.53 → 95.45 |

Taper Off on both builds, same session:

| Row | Completed updates/s | Completed p99 gap ms | Fresh input updates/s |
| --- | ---: | ---: | ---: |
| Paintbrush 92 px | 148.50 → 234.38 | 10.21 → 7.84 | 147.70 → 193.46 |
| Paintbrush 92 px, Lifts | 125.34 → 174.52 | 19.27 → 17.99 | 106.47 → 140.84 |
| Brushed ink 52 px | 185.20 → 253.29 | 8.44 → 6.93 | 174.15 → 196.65 |
| Brushed ink 52 px, Lifts | 153.59 → 195.49 | 18.08 → 16.81 | 126.70 → 145.40 |
| G-Pen 18 px | 263.34 → 265.50 | 7.04 → 6.99 | 197.80 → 197.53 |
| G-Pen 18 px, Lifts | 207.39 → 207.82 | 14.73 → 15.14 | 151.51 → 151.52 |
| Marker 180 px | 152.85 → 155.80 | 11.07 → 11.28 | 151.47 → 152.00 |
| Marker 180 px, Lifts | 118.32 → 120.94 | 23.14 → 23.25 | 99.10 → 101.28 |
| Pencil 14 px | 257.82 → 257.62 | 6.98 → 7.10 | 197.77 → 197.36 |
| Pencil 14 px, Lifts | 203.53 → 201.64 | 15.30 → 15.66 | 150.54 → 150.15 |

Tapered Paintbrush Lifts misses the 22.2 ms p99 only on the candidate: every
tapered gesture's p99 is 30–31 ms against 19–20 ms with Taper Off. Tapered
Transparent glaze Lifts and Marker 180 px Lifts miss it on both builds.

## Stroke patches below 100%

Measured 2026-11-21 against `bd6ad1e02`: benchmark APKs in ABBA order, candidate
`0b1138906`, which redraws only a stroke's damage in cells below full size. Each
row has six five-second strokes per build at 25% on the 24 MP photo under an
empty paint layer, with the default prediction. The panel ran at 90 Hz.

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms | Composed texels per moving frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pencil 9 px | 285.96 → 310.63 | 6.00 → 5.07 | 197.69 → 197.78 | 9.41 → 8.25 | 131,072 → 3,808 |
| G-Pen 18 px | 280.30 → 301.98 | 5.97 → 5.22 | 197.36 → 197.89 | 9.32 → 8.69 | 131,072 → 4,544 |

A Paintbrush size ladder on the empty paint layer of the same drawing, between
the same two builds:

| Row | Completed updates/s, control → candidate | Completed p99 gap ms | Fresh input updates/s | Fresh input p99 gap ms | Composed texels per moving frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Paintbrush 30 px, 25% | 250.01 → 285.73 | 6.68 → 6.13 | 195.87 → 197.45 | 10.09 → 9.17 | 131,072 → 2,964 |
| Paintbrush 30 px, 50% | 256.47 → 286.77 | 7.63 → 6.93 | 193.04 → 195.91 | 10.95 → 9.89 | 131,072 → 5,342 |
| Paintbrush 100 px, 25% | 184.47 → 252.11 | 8.06 → 6.92 | 175.33 → 195.04 | 10.69 → 10.24 | 131,072 → 8,867 |
| Paintbrush 100 px, 50% | 203.78 → 262.44 | 8.71 → 7.59 | 178.41 → 194.26 | 11.34 → 11.05 | 262,144 → 21,747 |
| Paintbrush 300 px, 25% | 71.51 → 86.69 | 17.12 → 14.99 | 71.51 → 86.69 | 17.12 → 14.99 | 262,144 → 43,120 |
| Paintbrush 300 px, 50% | 76.80 → 104.61 | 17.80 → 13.63 | 76.80 → 104.61 | 17.80 → 13.63 | 524,288 → 125,370 |
| Paintbrush 600 px, 25% | 24.64 → 27.74 | 47.12 → 43.29 | 24.64 → 27.74 | 47.12 → 43.29 | 524,288 → 149,318 |
| Paintbrush 600 px, 50% | 27.34 → 32.54 | 41.86 → 37.41 | 27.34 → 32.54 | 41.86 → 37.41 | 1,048,576 → 439,820 |

The 300 px Paintbrush at 50% misses the 90 updates/s target on the control and
holds it on the candidate. At 25% it misses on both builds, and the 600 px
Paintbrush misses at both zooms on both.

## Stored image-source format comparison

Measured 2026-11-06–07: frozen `01fe577d9` → format commit 1 candidate APK
`5963a035…`, release Rust/unminified benchmark, P/C/C/P. Each build has six
six-second contacts per row on the 24 MP JPEG, factory density 240/font 1,
verified Adaptive 90 Hz and thermal 0. G-Pen is 1536 px; Smudge/Clone are 512 px.
Brushes count fresh GPU-completed updates; navigation counts actual canvas
presents. Rates are medians of contact summaries; gaps are the worst contact p99.

| Row | Hz, parent → candidate | Gap p99 ms, parent → candidate |
| --- | ---: | ---: |
| G-Pen above Photo | 22.782 → 22.697 | 104.773 → 108.276 |
| Smudge on Photo | 3.575 → 3.658 | 406.058 → 383.834 |
| Clone with Photo reference | 73.445 → 72.942 | 22.898 → 23.187 |
| Pan, Navigator closed | 67.315 → 67.273 | 22.437 → 22.411 |
| Pinch, Navigator closed | 66.497 → 66.497 | 22.411 → 22.403 |
| Pan, Navigator open | 79.063 → 79.073 | 22.357 → 22.342 |
| Pinch, Navigator open | 73.388 → 73.459 | 22.391 → 22.401 |

Every row misses the tier in both builds. The initial G-Pen CPU signal also
moves in the later control; no CPU/GPU cost over 5% repeats beyond both controls
and their spread. Smudge CPU and Clone rate/gap retain smaller costs in the
[ABBA results](../../artifacts/issue24-impl/formats-c1-tablet-results.md).
These Photo/PaintBase fixtures save **0 B** in commit 1; its storage saving is
limited to image objects. First-touch primers do not prove encoded-cold state.

## Current-photo preview comparison

Measured 2026-11-01 on the reference MovinkPad 11: parent `7c771ed66` → P1
`7590c695b`, optimized release Rust/benchmark APKs differing only in native code.
Factory density 240/font scale 1, actual 90 Hz and thermal 0 are verified.
Each build primes, then runs three eight-second contacts per row on the Sony
6000 × 4000 photo at Fit, or the default 1920 × 1440 paper at the helper's Fit.
All 54 navigation contacts and six G-Pen strokes pass their harness assertions.
Rates are median moving SurfaceFlinger presents; gaps are the worst contact p99.

| Navigation | Parent presents/s | P1 presents/s | Worst gap p99, ms, parent → P1 |
| --- | ---: | ---: | --- |
| Photo, Navigator closed, pan | 68.692 | 68.692 | 22.391 → 22.377 |
| Photo, Navigator closed, pinch | 53.441 | 69.974 | 100.466 → 22.360 |
| Photo, Navigator closed, rotate | 63.015 | 62.925 | 22.408 → 22.436 |
| Photo, Navigator open, pan | 80.764 | 80.726 | 22.340 → 22.340 |
| Photo, Navigator open, pinch | 63.950 | 76.894 | 55.799 → 22.367 |
| Photo, Navigator open, rotate | 72.561 | 72.537 | 22.373 → 22.388 |
| Default paper, pan | 71.512 | 71.512 | 22.354 → 22.399 |
| Default paper, pinch | 70.130 | 70.385 | 22.392 → 22.402 |
| Default paper, rotate | 64.243 | 64.371 | 22.408 → 22.383 |

Closed/open pinch improves 30.94%/20.24%; other rates stay close. Every row
retains a shared miss against 85.5 presents/s and 22.222 ms; no passing row
becomes a miss. The helper's default-paper Fit is not a saved-camera check.

G-Pen 1536 px uses a contained 310 × 150 px ellipse, Navigator closed, 200 Hz
stylus input and one undone primer. Fresh rates count input-attributed GPU
completions, not scanout. CPU values below are medians of per-contact quantiles.

| Brush diagnostic | Parent | P1 |
| --- | ---: | ---: |
| Fresh updates/s, median | 28.821 | 28.809 |
| Fresh completion-gap p99, worst ms | 47.705 | 44.139 |
| Callback wall p50/p99, ms | 33.026 / 43.924 | 33.266 / 43.636 |
| Owner thread CPU p50/p99, ms | 12.061 / 23.048 | 12.056 / 23.504 |
| Post-stroke GPU allocated/reserved, median MiB | 1426.943 / 1450.199 | 1435.479 / 1458.199 |

Both builds miss 90 fresh updates/s and 22.222 ms. Callback wall includes waits;
allocator values are three boundary samples per build, not continuous peaks.
Contact queue/completion observations do not establish physical first-dab latency.
Low/Top remain unmeasured. Exact APK/source hashes, full-contact
counts/onset/longest gaps, CPU/allocator
samples and setup/cleanup faults are in
`artifacts/issue24-impl/m11-part1-android-validation.md`.

## Navigation presentation

Measured 2026-10-25 on the reference Wacom MovinkPad 11, comparing `2d7c4d5d7`
with the presentation-admission and renderer-cache fix, final optimized APK
`55febd3740001e0ca1f89c1761e1995ade72ea5bb8b8aa96da497680c67b623d`.
Each row has three independent eight-second moving contacts, warm required
shaders, actual 90 Hz display mode and thermal status 0. Factory density 240,
font scale 1 and physical resolution are verified; the inherited density 280
and font scale 0.85 are restored afterward. Adaptive is enabled only for the
private test app as required above. Earlier density-280 runs are separate
matched diagnostics. Baseline and fixed builds use an identical test APK per
row; default-camera setup verifies accepted Save/Restore, host publication,
fresh completed GPU frames and the displayed paper pose before every contact.
Rates are median SurfaceFlinger canvas presentations, independently matched to
the latency ring. The photo is the 6000 × 4000 tier reference at Fit; default
paper uses the startup camera, Sketch workspace and Coldpress Naturalwhite at
strength 100. Navigator conditions remain separate.

| Workload and motion | Baseline fps | Fixed fps | Gain | Worst contact gap p99, ms | 90 Hz rate and gap target |
| --- | --- | --- | --- | --- | --- |
| Default 1920 × 1440 paper, rotate | 71.56 | 86.08 | +20.3% | 22.332 | Not met |
| Default 1920 × 1440 paper, pinch | 71.34 | 77.76 | +9.0% | 22.390 | Not met |
| 24 MP, Navigator closed, pan | 55.88 | 66.53 | +19.1% | 22.401 | Not met |
| 24 MP, Navigator closed, rotate | 51.99 | 61.10 | +17.5% | 22.450 | Not met |
| 24 MP, Navigator closed, pinch | 57.84 | 66.69 | +15.3% | 22.414 | Not met |
| 24 MP, Navigator open, pan | 63.86 | 77.95 | +22.1% | 22.345 | Not met |
| 24 MP, Navigator open, rotate | 58.55 | 70.39 | +20.2% | 22.367 | Not met |
| 24 MP, Navigator open, pinch | 66.62 | 73.63 | +10.5% | 22.363 | Not met |

Default rotation clears the 85.5 presentations/s floor, but its gap p99 exceeds
the 22.222 ms limit. No row meets both gates in all three contacts. The
presentation shader and quality settings are unchanged. The default camera is
restored in both model and displayed canvas; excluded startup screenshots also
record a whole-window Android transition, separate from paper motion.

Default rotation input-queue p95 rises from 1.88–2.07 to 10.46–10.60 ms;
default pinch rises from 1.99–2.09 to 15.38–15.60 ms. The driver presentation
call delays the owner despite low CPU work. This is a throughput improvement
with a response tradeoff. Vendor CPU-trace parse warnings remain; presentation
timestamps agree exactly with the independent latency ring. All per-contact
values, geometry, warnings, excluded setup attempts and provenance remain in
`artifacts/nav-fix-qualification-20261024/mid-factory240/comparison.json`.

### Touch gesture pinch diagnostic

Measured 2026-10-25 on Wacom MovinkPad 11 using the private unminified
`benchmark` APK, optimized Rust `release` profile, 6000 × 4000 reference photo
at Fit, light theme and Low glass. Each condition primes once and records
three five-second native two-finger pinches. Density is 240, font scale 1 and
thermal status 0. The active display remains **60 Hz**; these results do not
qualify the 90 Hz tier or establish a matched regression comparison.

| Navigator | Canvas presents during each complete contact | Full-contact presents/s | Full-contact gap p99, ms | First canvas present after contact start, ms | Longest gap including contact edges, ms |
| --- | --- | --- | --- | --- | --- |
| Closed | 212 / 221 / 223 | 42.36 / 44.12 / 44.44 | 66.99 / 66.95 / 50.23 | 21.63 / 76.55 / 68.17 | 117.25 / 100.36 / 100.49 |
| Open | 242 / 249 / 250 | 48.21 / 49.69 / 49.87 | 33.53 / 33.70 / 33.55 | 2.79 / 77.89 / 79.28 | 117.23 / 77.89 / 79.28 |

Actual SurfaceFlinger canvas presents are counted only inside each contact's
boot-clock start/end interval, including any previously queued frame presented
there. The first-present onset is consequently not an input-to-visible latency
measurement. Contact durations are 5.004–5.018 s closed and 5.011–5.019 s open.
The collector's submission-attributed first-to-last rates are 42.42 / 44.63 /
44.88 and 47.92 / 50.43 / 50.63; their gap p99 values are 66.99 / 66.99 / 66.98
and 66.97 / 50.26 / 50.24 ms. These include presentations 24–42 ms after lift;
full-contact accounting above retains the onset and excludes those tails.

Evidence is retained in `artifacts/touch-performance-analysis/`, including raw
run JSON, exact latch/display-present timestamps, extraction SQL, trace hashes
and processor warnings. Vendor systrace parse failures remain; the presentation
join uses FrameTimeline and SurfaceView buffer numbers. The build log records
optimized `release`, but measured APK hashes and a build-time dirty-source
snapshot were not retained before build scratch cleanup. The build uses `d141f10ba` plus the uncommitted gesture candidate; the
separately captured analysis-time source manifest cannot prove the exact measured
tree. Current-revision 90 Hz qualification remains unmeasured.

### Brush and pending-filter controls

G-Pen 1536 px on the 24 MP photo at Fit, Navigator closed, pressure 1 and
physical inclination 40°, uses nominal 200 Hz input. Fresh input-attributed GPU
completions are 31.67 / 31.48 / 31.47 → 30.89 / 31.10 / 31.12 updates/s;
completion-gap p99 is 40.77–43.00 → 43.04–46.58 ms. The median changes by
−1.2%; both builds miss the full 90 updates/s brush requirement.

The earlier matched Gaussian Blur 85 interruption control at density 280 is
explicitly diagnostic: nominal one-second navigation takes 1.358 / 1.019 /
1.014 → 1.738 / 1.321 / 1.020 s, with only one attributable present per probe.
Both builds retain severe response misses. It does not qualify factory-scale
filter performance; raw witnesses remain in
`artifacts/nav-fix-qualification-20261024/mid/gaussian-comparison.json`.

## Operations

### Artistic cell filters

| Filter at insertion defaults, painting into its input | Fresh filtered updates/s | 90/s target |
| --- | --- | --- |
| Dither Spread, Spread 16 px / cells 4 px / Density 100% | Unmeasured | Open |
| Scatter, Spread 20 px / cells 3 px / Density 100% | Unmeasured | Open |
| Crystallize, cells 16 px / Stretch 25% | Unmeasured | Open |

The portable native-pixel algorithms use fixed sampling counts. Their
[contracts and footprints](../reference/runtime-filters.md#dither-spread-scatter-and-crystallize)
apply at every tier. Correctness tests and desktop diagnostics do not qualify
fresh filtered completion rate, age, gaps or settling on this reference device.

### Dither cell sizes

| Cell size, 512 px brush | Completed updates/s on the tier canvas | 90/s target |
| --- | --- | --- |
| 2–50 px | Unmeasured | Open |

Existing Dither measurements use 1 px cells.

### Scatter cell sizes

| Cell size, 512 px brush | Completed updates/s on the tier canvas | 90/s target |
| --- | --- | --- |
| 1–50 px | Unmeasured | Open |

Scatter now uses stable staggered cells and retained stroke-start pickup.
Earlier Scatter measurements do not qualify this algorithm.


### Smoothing

Measured 2026-10-25 on the reference MovinkPad 11 with speed adjustment removed,
using G-Pen 1536 px above the 6000 × 4000 photo at Fit. Each row has three
warmed five-second contacts, factory density 240, font scale 1 and thermal
status 0 before and after. Rust uses the release profile; the benchmark APK is
unminified. Its SHA-256 is
`90f681b01e0518e7525ac892a4b0d44f73a8dd6c2b0eb0f935ac42a814172c72`.

The private app remains at 60 Hz because its Adaptive entry was not enabled.
These are diagnostics, with no 90 Hz qualification or matched baseline.

| Smoothing | Completed canvas updates/s, range | Fresh input updates/s, range | Fresh completion gap p99, range | 90/s and 22.22 ms target |
| --- | --- | --- | --- | --- |
| 6, default | 29.27–29.50 | 29.27–29.50 | 42.42–44.93 ms | Not met |
| 100 | 26.53–26.72 | 26.53–26.72 | 48.00–48.46 ms | Not met |

Raw measurements and device witnesses remain in
`artifacts/remove-smoothing/android-performance-default-report.txt`,
`artifacts/remove-smoothing/android-performance-max-report.txt` and
`artifacts/remove-smoothing/android-performance-after-device.txt`.

### Checked upload comparison

Measured 2026-10-25: `e038e3361` baseline, `c1b215667` checked dab/style upload
growth, then the baseline again. Optimized release/R8 builds use the reference
24 MP photo at Fit, factory density 240 and font scale 1, thermal status 0,
and three warmed five-second gestures per successful row. The private app's
Adaptive setting and actual 90 Hz surface period are verified after each setup.
Dither paints Photo; the other rows paint an empty layer above it.

| Row | Baseline / candidate / baseline, completed updates/s | Gap p99, ms | 90/s and gap target |
| --- | --- | --- | --- |
| G-Pen 1536 | 38.07 / 38.29 / 38.29 | 34.46 / 34.61 / 35.00 | Not met |
| Spray 1024 | 62.29 / 62.40 / 63.25 | 74.19 / 73.85 / 77.06 | Not met |
| Dither Blender 512 | 62.50 / Missing / 62.83 | 29.10 / Missing / 29.25 | Open |
| Wet Round 512 | 97.52 / 97.74 / 96.99 | 15.87 / 16.13 / 15.57 | Met for this fixture |
| G-Pen 1536, changing preview | 37.71 / 37.27 / 37.29 | 36.57 / 34.96 / 35.94 | Not met |

Wet Round's candidate contacts range from 93.34 to 97.85 completed updates/s;
its fresh-input rate agrees with the completed rate. This does not qualify
other footprints or replay. The candidate Dither contact consumes input but
does not advance the document revision; it times out with no renderer error or
pending work. Both baseline phases author successfully. The failure remains
unclassified, with no established cause or candidate throughput result. Matched
camera, brush and input witnesses are retained alongside exact APK/source proof
in `/mnt/localssd/capycanvas9-stability-android-artifacts/ad5-reference/`.
Genuine late sensor correction and whole-stroke replay remain unmeasured.

Startup on the tier photo and first-use tool preparation are unmeasured on
this reference device. Earlier idle-catalog measurements describe their named
builds, not the current startup policy. See [startup preparation](responsiveness.md#demand-driven-startup)
for the Apple diagnostic and its limits.

The earlier M3 G-Pen comparisons use clean `192601dac` and the authored-model
candidate built on that revision (BUILD29/32). The cutover landed as `b3f6f8e51`;
the intervening footer/preview UI changes do not change the measured renderer.
Earlier operation rows and 83/BUILD15 effect and transform probes apply only
to their named binaries. The [selected-pixel preview diagnostic](#selected-pixel-previews)
does not qualify current selected-transform presentation.

Overall M3 performance qualification remains pending. Matched release offscreen
runs on the desktop RTX PRO 6000 compare frozen `192601dac` with the authored
candidate. Navigation CPU p95 improves in every comparison, with unchanged
camera/work/cache counters and zero source misses or recomposition. Completed
p95 exceeds 5% in 7/15 cold and 8/15 warmed observations; warmed native-scale
excesses repeat in all three pairs (+0.024–0.178 ms). All p99 shifts stay below
+1 ms. These completion spans include host queue polling, not GPU timestamps.

The 100-repeat sixteen-layer bottom-paint ABBA comparison retains exact PNGs,
frame/work counters and 110,624,776 bytes of capture backing. CPU-submit bounds
pass both temporal pairs. The reverse pair exceeds completed-motion p95 by
7.09% (+0.041 ms), loses 6.23% throughput and adds 1.025 ms to pen-up p99;
the forward pair passes. These excesses remain unresolved and do not qualify
reference-tablet rates or physical input-to-present response. Exact observations
are under `artifacts/format/m3-uninstrumented-34/` and
`artifacts/format/m3-final192-ordinary-fixture/measurements/`. Earlier passing
`4a2cf6aa0` diagnostics remain in their own artifacts and do not override these
current-source results.

The 2026-10-08 navigation rows use three 5 s gestures on the 24 MP photo,
actual SurfaceFlinger presentations, and thermal status 0. The brush/canvas
and matching gesture were warmed; optional full-catalog `shaders_ready` was
false. Source: `067f5cbb7` plus the uncommitted navigation candidate
(`navigation.rs` SHA-256 `2c0e9c5a7eee70c3e881ba9810a286cbe5a49ca1059d23a18a3892c8d1354d79`);
optimized APK SHA-256 `e74cd6b9b8f0dc15e1beb2f5e6ff6348bae20025ebc6e1f6adbd9dca7682d462`.

| Operation | Target | Measured | Source |
| --- | --- | --- | --- |
| Startup and first-use shader preparation | [Latency limits](responsiveness.md) | Unmeasured with required-only startup and optional paper-lighting admission on this reference device | [Apple diagnostic](responsiveness.md#demand-driven-startup); no tier qualification |
| Default Android launch callbacks | Latency diagnostic | Not yet measured on the ctk client | |
| Tool cursor hover, with and without brush size | 90 | Unmeasured on the reference tablet | [Top-tier rendering measurements](top-tier.md#tool-cursors) do not qualify this tier |
| Pan: Hand tool, one or two fingers | 90 | **Both miss.** 75.09–75.29 → 75.39–75.48 presented fps, p99 22.35 ms, 24 MP photo | 2026-12-12, `dd4bf5f84c` → swapchain image count; paired 10 s gestures, debug APK with the `dev-perf` Rust profile, official photo at Fit; `artifacts/pacing/2026-12-12-android-image-count/` |
| Pinch zoom | 90 | **Both meet the 95% line.** Navigator closed 84.89 → 86.88 (86.57–87.39) presents/s, p99 22.33 → 15.07 ms; open 84.97 → 87.18 (86.79–87.38), p99 22.33 → 11.22 ms; final commit 84.79 → 86.18 (85.97–86.39) closed; 24 MP tier document | 2026-12-14, `866f7b7817` → reuse the display level a pinch left; six runs a build closed, three open, three for the final commit; alternating control and fix blocks of three 5 s rapid pinches (`GateInput pinch`, about two cycles a second), Diagnostics closed, factory display settings, thermal 0, debug APK with the `dev-perf` Rust profile; `artifacts/pinch-scene/level-reuse/` |
| Mouse-wheel pan and Ctrl-wheel zoom, including held navigation buttons | 90 | Unmeasured on the reference tablet | [Wheel input contract](../ui/shared-ui.md); desktop correctness checks do not qualify this tier |
| Two-finger rotate | 90 | **Both miss.** 75.49–78.60 → 75.49–76.20 presented fps over six pairs, p99 22.34–22.36 ms, 24 MP photo | 2026-12-12, `dd4bf5f84c` → swapchain image count; paired 10 s gestures, debug APK with the `dev-perf` Rust profile, official photo at Fit; `artifacts/pacing/2026-12-12-android-image-count/` |
| Rotation snapping: two fingers and Rotate View | 90 | **Unqualified diagnostic:** 59.698–59.706 total presents/s at 60 Hz, including stationary snap holds; moving-only rate unmeasured | [Rotation snapping](#rotation-snapping), 2026-10-24 |
| Smooth Zoom tool, left/right | 90 | **Misses:** 50.20–50.33 presented fps, p99 67.00–83.73 ms, 24 MP photo, Navigator open, thermal 0 | Measured 2026-10-09, optimized 1.0.12 APK `ef20cbb3`, navigation `cbcee39a`, base `ee4805dfe`; `artifacts/navigation-controls/zoom-audit-20261009/post-rebase/mid/` |
| Smooth Zoom tool, up/down | 90 | **Misses:** 50.03–50.28 presented fps, p99 66.99–117.22 ms, 24 MP photo, Navigator open, thermal 0 | Measured 2026-10-09, optimized 1.0.12 APK `ef20cbb3`, navigation `cbcee39a`, base `ee4805dfe`; `artifacts/navigation-controls/zoom-audit-20261009/post-rebase/mid/` |
| Footer zoom and rotation sliders | 90 | Unmeasured on the reference tablet with slider snapping enabled | [Shared slider behavior](../ui/shared-ui.md#drawing-and-navigation) |
| Navigator drag | 90 | Not yet measured on the ctk client | |
| Pan with Navigator open, checkerboard shader | 90 | Diagnostic: 60.33–60.43 renderer submissions/s; submission interval p99 19.12–19.25 ms. Presented FPS unmeasured; target unqualified | 2026-10-17, three warmed 5 s gestures, 24 MP tier photo, thermal 0; release APK `e38cf984`, base `5cee14be0` plus shared white/gray checker colors; `artifacts/checker-android/mid/` |
| Brush-cursor hover | 90 | | |
| Placed-photo drag (24 MP photo) | 90 | screen 59.0/s; renderer 99.4 completed updates/s, Navigator closed | Transform presentation below; 90 Hz not met |
| Pixel transform handle drag: Free, Uniform, Skew or Rotate | 90 | Free: screen 59.2/s; renderer 182.1 completed updates/s, Navigator closed | Transform presentation below; 90 Hz not met |
| Pixel transform: Distort or Perspective | 90 | Distort: screen 59.2/s; renderer 168.2 completed updates/s, Navigator closed | Transform presentation below; 90 Hz not met |
| Pixel transform: Warp | 90 | screen 59.0/s; renderer 72.5 completed updates/s, Navigator closed | Transform presentation below; 90 Hz not met |
| Selection transform, full canvas | 90 | Diagnostic only: handle 60.03–192.68 renderer submissions/s; Distort 101.67–191.57/s on a filled 24 MP canvas. Presentation and reference-photo qualification remain open | [Selected-pixel previews](#selected-pixel-previews), 2026-10-09 |
| Move tool layer drag | 90 | | |
| Object Layer placement, Move and Scale/Rotate | 90 | Current Object-layer simplification unmeasured on the reference tablet | [Qualification gap](known-gaps.md) |
| Vector layer: G-Pen 24 px on 20,000 paths | 90 | **Met.** 163.9–178.4 completed updates/s | [Vector layers](#vector-layers), 2026-10-21 |
| Vector paths: Move drag, 1 / 100 / 5,000 paths | 90 | **Met.** 89.2–89.6 presented/s at 90 Hz, p99 ≤11.5 ms, start 42–63 ms | [Vector layers](#vector-layers), 2026-10-20 |
| Vector paths: Scale/Rotate, eraser, Outline width scrub | 90 | **Met** except the 5,000-path width scrub (24.7–24.9 updates/s); Edit Points **met** (89.4–89.6/s) | [Vector layers](#vector-layers), 2026-10-21 |
| Navigation over a crowded vector layer | 90 | **Not met.** Pan 57.8–58.2, pinch 56.7–58.4, rotate 54.8–55.1 presented/s at 90 Hz, with or without 5,000 paths selected | [Vector layers](#vector-layers), 2026-10-20 |
| Marquee, Lasso or Polygon drag | 90 | | |
| Enclose and Fill: loop drag and navigation during completion | 90 | Motion unmeasured on the reference tablet; completion checks do not qualify 90 Hz | [Reference Fill completion](#reference-fill-completion) |
| Reference Fill completion, 24 MP | Cold and warm response | **Warm regression remains:** final three-reference ABBA is +10.23% versus M5. First-open results are on the low tier | [Reference Fill completion](#reference-fill-completion) |
| Selection Brush or Quick Mask, 1536 px | 90 | **Not met** on the TCL 9491G as a 60 Hz stand-in: G-Pen in Quick Mask 0.34 → 0.34 presented/s at 1536 px, 59.9 → 59.8/s at 64 px | 2027-01-01, `c1524d516e` → `a312bda889`, 3 passes each |
| Grow, Shrink or Feather drag, full canvas | 90, soft | | |
| Paper Scale drag with relief preview | 90 | Unmeasured on the reference tablet | Canvas-bar `paper-scale-drag`; [Paper rendering](../development/paper.md#rendering-and-performance) |
| Pointwise adjustment slider: Levels, Curves, Exposure, Hue/Saturation, Color Balance, White Balance, Black & White | 90, soft | | |
| Neighbourhood filter slider: Gaussian Blur, Unsharp Mask, Edge-Preserving Smooth | 90, soft | Gaussian at 50%: 7.2/s small, 4.6/s large fresh completed canvas updates; UI 58.7–59.3/s and 40.3–41.8/s. Fit: 38.9/s and 26.1/s fresh canvas updates | Spatial composition comparison below; target not met; other filters unmeasured |
| Saved spatial lengths beyond editor bounds, including Gaussian sigma >85 | 90, soft | Unmeasured | Full authored lengths need moving-frame qualification; earlier capped-value measurements do not apply |
| Animated or warping filter: Domain Warp, Ripple | 90, soft | **Unqualified.** Non-reference Mali-G57 MC2 tablet, 6000 × 4000 at Fit: Ripple 87.6 ms, Domain Warp 113.1 ms per animated frame, from 3.3–3.8 s; reference tablet unmeasured | [Animated filters diagnostic](#animated-filters-diagnostic), 2026-10-18 |
| Fill layer or gradient-fill edit | 90, soft | Solid Color revision unmeasured on this reference device | [Low-tier measurements](low-tier.md#solid-color-fills) do not qualify this tier |
| Paper Texture visibility, Light and Shows through paint drag | 90 | **Unqualified.** Non-reference XP-Pen, 24 MP: 55.6–60.9 completed canvas updates/s, UI 83.1–88.9/s; reference tablet unmeasured | [Paper lighting diagnostic](#paper-lighting-diagnostic), 2026-10-18 |
| Navigation with proof or tone guide shown | 90 | | |
| Gradient drag | 90 | | |
| Figure or ruler drag | 90 | | |
| Layer opacity scrub | 90 | **Not met.** 10.2 → 20.3 presented/s, p99 gap 122 → 66 ms, with 8 painted layers and the top one selected; 9.1 presented/s, p99 gap 134 ms, with the bottom one selected, before live edits were drawn straight into the canvas window | 2026-12-24, `2c09a36131` without and with that change, `bench_android.py --journeys layer-opacity`, 4 warm passes; bottom layer `b8c6af27b5`, 9 warm drags |
| Layer reorder drag | 90 | Not yet measured on the ctk client | |
| Layer row swipe | 90 | Not yet measured on the ctk client | |
| Workspace-manager row swipe and reorder | 90 | Unmeasured on reference hardware; functional input checks do not qualify moving-frame timing | [Workspace manager](../ui/default-workspaces.md#workspace-manager) |
| Layer thumbnail selection animation | 90 | Current touch gesture unmeasured at 90 Hz; earlier 60 Hz observations do not qualify. | Isolated outline; measurement below, 2026-10-05 |
| Attached filter drag inside a clipping run | 90 | Not yet measured on the ctk client | |
| Layer swipe right: alpha lock (24 MP photo) | 90 | Not yet measured on the ctk client | |
| Navigation with 16 visible paint layers | 90 | | |
| Drawing between 16 photo layers, G-Pen 1024 px (17 visible layers) | 90 | **Not met.** BUILD32: 74.733–75.449 fresh updates/s; fresh gap p99 18.465–18.871 ms, Linear | [Current middle-layer comparison](#drawing-in-the-middle-of-sixteen-photo-layers); measured comparison bounds pass, 90/s remains missed |
| Panel, tab, column or toolbar drag and docking | 90 | Not yet measured on the ctk client | |
| Android palette pill opening at the work-area edge | 90 | Not yet measured on the ctk client | |
| Android tool bubble drag through four neighbours | 90 | Not yet measured on the ctk client | |
| Web tool bubble drag through four neighbours | 90 | Not yet measured on the ctk client | |
| Tool Set hover and press animation | 90 | Not yet measured on the ctk client | |
| Panel or column resize | 90 | Not yet measured on the ctk client | |
| Pen pressure and tilt utilities, curves and live previews | 90 | 87.74–89.25 presented fps; 11.17–22.33 ms gap p99 | [Current utility measurements](#pen-response-utilities); all rate floors pass, two cases narrowly miss the 22.2 ms gap limit |
| Windows tool bubble drag through four neighbours | 90 | Not yet measured on the ctk client | |
| Windows HDR color bubble drag and intensity scrub | 90 | Not yet measured on the ctk client | |
| Apple tool bubble drag through four neighbours | 90 | **Unqualified.** Reference hardware remains unmeasured; the M2 Pro Mac diagnostic uses the 61 MP canvas and does not measure the whole native overlay | [Apple native measurements](top-tier.md#apple-native-measurements), 2026-10-24 |
| HDR color bubble drag and intensity scrub | 90 | Not yet measured on the ctk client | |
| Android drawer open and close | 90 | Not measured on the reference device; 60 Hz stand-in below | [Drawer open and close](#drawer-open-and-close) |
| Web drawer opening | 90 | Not yet measured on the ctk client | |
| Zen fade, expanded configuration and dialog page transitions | 90 | Unmeasured on the reference tablet; controlled-clock and input checks do not qualify presentation timing | [Shared chrome](../ui/shared-ui.md#window-chrome-and-zen-mode); [numeric controls](../ui/numeric-controls.md) |
| Grouped tool menus, drawer switching and tile drag | 90 | Not measured on reference hardware | [Tool variations](../ui/panel-customization.md#tool-variations); desktop functional checks do not qualify this tier |
| Colour wheel or picker drag | 90 | Not yet measured on the ctk client | |
| Slider and value scrub: size, opacity, flow | 90 | **Not met.** Size 62.0 presented/s, p99 gap 22 ms, limited by the GPU; opacity and flow unmeasured | 2026-12-24, `c26b205ad4`, `bench_android.py --journeys size-slider`, 3 warm passes |
| Size and Strength sliders moved while the pen draws, 32–128 px | 90 | **Not met** on the TCL 9491G as a 60 Hz stand-in: 58.5 → 58.4 presented/s, p99 gap 33 → 33 ms | 2027-01-01, `c1524d516e` → `a312bda889`, 3 passes each |
| Edit Last Stroke, slider on a 128 px line | 90 | **Not met** on the TCL 9491G as a 60 Hz stand-in: Size 49.3 → 50.5 presented/s, p99 gap 50 → 33 ms; Strength 50.5 → 50.9/s, 33 → 33 ms | 2027-01-01, `c1524d516e` → `a312bda889`, 3 passes each |
| Toolbar Size/Strength: Show value and Expand to fit | 90 | Unmeasured on reference hardware; functional platform journeys do not qualify this tier | [Slider display checks](../ui/toolbar-components.md#checks), 2026-10-25 |
| Canvas action bar show, hide and move | 90 | Current presented cadence unmeasured at 90 Hz; older UI phase timings do not qualify. | `cbfad9e5`, 2026-09-26 |
| Tool Options or panel content change | 90 | Current presented cadence unmeasured at 90 Hz; older UI phase timings do not qualify. | `cbfad9e5`, 2026-09-26 |
| List scrolling: layers, brushes, filters | 90 | Not yet measured on the ctk client | |
| Menu open and close | 90 | **Not met.** Main Menu open 85.0 fps, close 83.3, "…" open 86.3, "…" close 88.3; p99 22.3 ms; late frames 4% | [Menu open and close](#menu-open-and-close), 2026-12-20; application menu heading switching unmeasured |
| G-Pen 1536 px stroke with a pending language change | 90 | **Not met.** 56.80 fresh updates/s (52.40–56.99), completion-gap p99 32.08–34.97 ms | Language-change diagnostic below; synthetic owner replay, no scanout qualification |

## Reference Fill completion

The 2026-11-06 opaque-fragment split compares `009e858f8` with the split
on the same 24 MP, three-reference second-fill protocol. Two complete ABBAs
retain all eight samples: mean visible-fill brackets are 2.025–2.183 s →
2.055–2.207 s, +27.17 ms (+1.29%) at midpoints, within the pooled control
spread of 36.66 ms. This measures split B; selected R changes only cold
compile order. It does not qualify motion or close the older M5 latency miss.
Individual samples and qualifiers are in
`artifacts/fill-tools/opaque-split/cp3/warm/pooled-report.json`.

The final 2026-11-03 native ABBA compares M5 `c668c28ba` with frozen main
`6e22fc3e7` on MovinkPad 11: 6000 × 4000, three references, enclosed cell,
two fills per launch, timing the second fill. Each arm has two samples, at
matched density 280/font scale 1 and thermal status 0. This comparison precedes the native compiler worker-count change.

| Warm tap measurement | M5 | Main | Result |
| --- | ---: | ---: | --- |
| Mean visible-fill bracket | 1.581–1.746 s | 1.756–1.912 s | **+10.23%** at bracket midpoints; misses 5% |
| Mean GPU paint | 39.370 ms | 64.906 ms | Still-result work; not motion qualification |

Request-to-mask time is unavailable in this audit. These native tap-to-visible
measurements do not qualify 90 Hz motion. Build hashes, individual brackets,
GPU counters and render-thread phase means are in
`artifacts/fill-tools/final/section4-mid/results.json`.

The largest admitted drawing is 15,494 × 9,460 (146.57 MP). Both main and the
same build without region preparation publish the outline, then Flat All Areas
rejects admission with “Too large for this device’s available memory.” Neither
publishes a Flats layer or completion time. The earlier outline timeout did not
recur; removing background preparation does not remove this capacity limit.

Earlier one-reference M4a.1 comparisons against pre-M4a `ccf1e0110` had
conservative warm bounds of +3.990% for a cell and +4.486% for the background;
that protocol does not qualify the final three-reference row. The retained
capture mappings are in
`artifacts/fill-tools/m4a1-preview-integration-native/capture-acquisition/`.
The older 24 MP eight-reference headless checks OOM on both arms; native
checks do not observe a completed fill within 120 seconds. That capacity row
remains unqualified. Historical samples and the Off-path/scalar-capture
comparisons remain in `artifacts/fill-tools/m4a-device-matrix/`,
`artifacts/fill-tools/m4a-native-audit/` and
`artifacts/fill-tools/final/r3b-c3b/`.

## HDR color bubbles

The 2026-10-24 Wacom MovinkPad 11 diagnostic uses the HDR bubble port published
as `712b4a18a`, the 6000 × 4000 reference photo in an F16 drawing at Fit with an
empty paint layer, and default Low glass. The bubble size, neighboring bubbles,
warmup and three six-second contacts follow the
top-tier protocol.

The active display reports 90 Hz and thermal status stays at 0. The device's
preexisting density override of 280 is preserved. Adaptive refresh is enabled
only for the private test app, then restored to its previous value. These
settings limit the measurements to a diagnostic; they do not establish the
default-display qualification required by the tier.

| Motion | Actual app-window presents/s, three trials | Worst presentation gap p99 |
| --- | --- | --- |
| Drag through four neighbors | 58.393 / 86.642 / 85.604 | 55.825 ms |
| Intensity | 50.746 / 49.114 / 45.570 | 55.820 ms |

The first drag contact misses the 85.5 fps floor, and all three miss the 22.2 ms
gap limit. All intensity contacts miss both criteria and visit only 154–167
distinct values per contact. No tier target is marked met. Evidence, exact
source/APK hashes and setting-restoration records are in `artifacts/hdr-color-bubble-ports/android/`.

## Native palette opening

The 2026-10-23 shared geometry change includes the open palette pill in desk
bounds. Light/dark native touch journeys passed on MovinkPad 11 and MovinkPad Pro
14. Each moves the wheel toward the bottom-right, reopens the pill after drag
release, checks its full bounds and both buttons, and verifies that Next advances
once and Previous restores the name. On this tablet the pill bottom is 1415.5 px
inside the 1440 px workspace; the top tablet has the same 24.5 px clearance.

The release-Rust, nondebuggable, unminified benchmark APK is SHA-256
`27d0bd478031fe5b5cd521f55f02a2d8357fe7a9aa703ebaa1d211e35f9e9657`.
Test APK `225cd5c700ab57497028eb209db465a5a9826ef5ab7e2e4943f9ab15f3720376`
records three native palette-bead taps on the prescribed 6000 × 4000 photo at Fit,
default glass, 90 Hz display and thermal status 0. The retained production
`BubbleInteraction.active` flag brackets each diagnostic, while cached semantic
bounds record individual drawn poses. No full-model reads occur during a window.

| Opening | Production-active window | Actual app-window presents | Distinct wheel poses | Distinct poses per neighbor |
| --- | --- | --- | --- | --- |
| 1 | 62.319 ms | 4 | 2 | 1 each |
| 2 | 75.452 ms | 3 | 2 | 1 each |
| 3 | 54.882 ms | 3 | 3 | 1 each |

The wheel clamps in one step; the third sample also has a one-pixel adjustment.
This is not sustained animation or a neighbor return. Production-active time
includes request/settling bookkeeping beyond the changed pose, so dividing its
presentation count by that duration would not qualify moving FPS. A window with fewer than two presentations cannot yield an inter-presentation
interval; the collector rejects sustained-FPS reports for these windows. The valid five-bubble drag measurements remain in their separate row.

The palette-opening workload retains the
short diagnostic without an FPS result. Reset and idle periods are excluded.
Raw presentation timestamps, per-transition drawn positions, build hashes and
both-theme bounds/screenshots are in `artifacts/bubbles/android-palette-growth/`.

## Native tool bubbles

The factory-settings comparison measured 2026-10-28 uses the MovinkPad 11
with its physical 1440 × 2200 display, density 240 and font scale 1. The
6000 × 4000 target photo has one empty paint layer above it at Fit, with
default glass. Release Rust and unminified, nondebuggable benchmark APKs run
under the same private application ID. One six-second native contact warms
the five-bubble path, followed by three measured six-second contacts. All four
neighbors visibly move. SurfaceFlinger actual app-window presents exclude
100 ms at each contact edge. The exact private Adaptive row enables 90 Hz at
the ready/go barrier. Thermal status stays at 0.

| Build | Actual presents/s, three contacts | p99 interval, ms | Result |
| --- | --- | --- | --- |
| Control `0ff9b5fc3`, APK `7c6741c7` | 89.236 / 86.123 / 86.642 | 11.249154 / 22.358231 / 22.328846 | Not met |
| Cached native shadows, APK `3a7bf7d7` | 89.236 / 88.717 / 89.066 | 11.248923 / 11.321539 / 11.268615 | Met |

The candidate passes the unchanged 85.5 presents/s floor and 22.2 ms p99 limit
in every contact. The panel's actual single-refresh interval is about 11.163 ms;
two-refresh gaps remain above 22.2 ms and are not rounded down. Their frequency
falls from 0.39% / 4.02% / 3.39% in the control to 0.39% / 0.97% / 0.58%.
FrameMetrics command-issue p99 falls from 8.529 / 12.766 / 13.402 ms to
7.182 / 7.331 / 8.381 ms. CPU sampling and Perfetto identify HWUI draw-command
replay and flushing as the affected work; those diagnostics do not qualify FPS.
The candidate records the existing clipped shadow contours in a retained
native layer, preserving their gradients while avoiding repeated path replay.
It uses `fe47fa222` plus the Android shadow cache.

The collector records and checks factory display settings and applies the actual
rate and p99 limits with `--target-hz`; report-only data without setting evidence
is marked diagnostic. Source/APK hashes, matched raw presentations, contact
windows, settings and profiling evidence are in
`artifacts/remaining-bubble-failures-20261028/`.

The native capture and edge comparisons below are diagnostic. Their saved
display dumps show a density override of 280 rather than the physical 240.
They were reclassified on 2026-10-28 and do not qualify tier performance.

The native capture comparison measured 2026-10-27–28 uses the 6000 × 4000 tier
photo, one empty paint layer, Fit view and default glass on the MovinkPad 11.
Both builds use release Rust and unminified benchmark APKs under a private
application ID. One six-second native touch contact warms the five-bubble path,
followed by three measured six-second contacts. All four neighbors visibly
move. Actual SurfaceFlinger app-window presents exclude 100 ms at each contact
edge. The exact private Adaptive row enables 90 Hz at the ready/go barrier and
is restored to Off after capture. Thermal status remains 0 throughout.

| Build | Actual presents/s, three contacts | p99 interval, ms | Result |
| --- | --- | --- | --- |
| Baseline `cb7b5b35a` plus renderer lint edits, APK `7bc941ea` | 88.891 / 86.302 / 87.160 | 11.330461 / 22.332923 / 22.332231 | Diagnostic |
| Startup guard and native capture fix, APK `060b1d33` | 89.063 / 86.815 / 86.820 | 11.276384 / 22.329923 / 22.331693 | Diagnostic |

Every contact clears the 85.5 presents/s floor. At the overridden density, both builds exceed the
22.2 ms gap limit in two contacts; the candidate's maximum gap is no larger than
the control's. The candidate uses `43f581594` plus the Android native-card
capture change. Frozen APK/test hashes, source patches, thermal records,
contact windows and actual presents are retained in
`artifacts/baseline-fixes-20261027/android-mid-motion-baseline/`,
`artifacts/baseline-fixes-20261027/android-mid-motion-candidate-final/` and
the adjacent provenance files.

The edge dismissal comparison measured 2026-10-27 uses the 6000 × 4000 tier
photo, one empty paint layer, Fit view and default workspace glass. Release Rust
and unminified benchmark APKs run under a private application ID. Each group
warms one six-second contact, then measures three six-second native touch
contacts through four visibly displaced neighbors. Actual SurfaceFlinger app
window presents exclude 100 ms at each contact edge. The private app's exact
Adaptive row enables 90 Hz at the ready/go barrier and is restored to Off after
capture. Thermal status remains 0 throughout.

| Build, alternating groups | Actual presents/s, three contacts | p99 interval, ms | Result |
| --- | --- | --- | --- |
| `origin/main` `a4068913f`, APK `bfdb8897` | 85.950 / 89.236 / 89.237 | 22.334230 / 11.311692 / 11.308231 | Diagnostic |
| Edge dismissal, APK `8821464e` | 86.820 / 86.296 / 88.719 | 22.331077 / 22.332615 / 11.290461 | Diagnostic |
| Same baseline, repeat | 88.546 / 88.716 / 86.647 | 22.172385 / 11.478462 / 22.331770 | Diagnostic |
| Same candidate, repeat | 88.717 / 86.475 / 85.604 | 11.319462 / 22.333538 / 22.347692 | Diagnostic |

Every contact clears the 85.5 presents/s floor. At the overridden density, both builds exceed the
gap limit; their rate ranges overlap, with lower candidate medians
in these groups. Raw contact windows, actual presentation timestamps, thermal
records, Adaptive restoration and APK hashes are retained in
`artifacts/bubble-edge/android-mid-baseline/`,
`artifacts/bubble-edge/android-mid-candidate/`, their adjacent `-repeat/`
directories and provenance files.

The bubble release fixes measured 2026-10-24 on the MovinkPad 11 use the same
6000 × 4000 photo, Fit view, default glass and three six-second contacts below.
The display runs at 90 Hz and thermal status stays at 0. The optimized arm64
benchmark APK is `3482d5832154d74191cc8c315e9a9f7d16c4d02115f98c544b1b69d67c4a0789`,
with test APK `529d2eb97ca16fdf5406da94b3ab61467ae98912db2bc42d78cc63bd43b43650`.
The measured source is `59722d105` plus the release fixes, including the shared
paper scheduling change. All contacts clear 85.5 presents/s; two exceed the
22.2 ms p99 limit, so the target remains unmet. The app's Adaptive switch is
restored to its original Off setting afterward. Raw presents, contact windows,
photo/source hashes and binary provenance are in
`artifacts/bubble-release/verification/android-mid-motion/` and
`artifacts/bubble-release/verification/benchmark-provenance.json`.

Measured 2026-10-23 on the MovinkPad 11, 6000 × 4000 prescribed photo at Fit,
default glass, 90 Hz app policy and thermal status 0 throughout. Benchmark APK
SHA-256 `5c2e4751ef908941013c5428a4e60fedba484423d515f53ecb5eb62d94dbee64`
uses release Rust and unminified, nondebuggable Android code. The separate white-box
test APK is `d6d185ad72095f5d687653ba6cda1c9eb6296a817b92638b94ec4c8ead785c45`.

`AndroidBubbleBenchmarkTest#fiveBubbleMotion` warms one six-second contact, then
moves one bubble through four settled neighbors in three six-second native touch
contacts. All four neighbors visibly move each time; canonical resets and settling
occur outside measured windows. The bubble collector polls the
app window's actual SurfaceFlinger presentation timestamps, excluding warmup and
100 ms at each contact edge. The ready/go gate enables the exact app Adaptive row
after instrumentation starts and resumes the same private Activity. The original
OFF setting was restored after capture.

| Build | Actual presents/s, three contacts | p99 interval, ms | Result |
| --- | --- | --- | --- |
| Bubble release fixes, APK `3482d583` | 85.784 / 89.064 / 86.820 | 22.339615 / 11.304000 / 22.329154 | Not met |
| Before primitive glass transport, APK `f589c1fa` | 86.642 / 89.238 / 86.475 | 22.336615 / 11.310384 / 22.333308 | Not met |
| Primitive glass transport, APK `5c2e4751` | 89.063 / 86.296 / 87.166 | 11.289538 / 22.330692 / 22.330384 | Not met |
| Previous release Rust, APK `7014e78c` | 86.475 / 86.988 / 86.647 | 22.331154 / 22.328077 / 22.330769 | Not met |

Both primitive-glass comparison builds meet the 85.5 presents/s floor but exceed
the fixed 22.2 ms p99 limit in two contacts. The comparison does not establish a
performance improvement. In the primitive-glass capture, FrameMetrics animation
p99 is 3.12–3.68 ms, layout ≤0.542 ms and
draw ≤0.560 ms; command issue is 9.12–12.70 ms and GPU duration 12.61–18.54 ms.
These are attribution proxies, not actual presents. Raw evidence is in
`artifacts/bubbles/android-mid-final-reference/` and
`artifacts/bubbles/android-mid-transport-reference/`; each includes a build manifest,
contact windows, thermal/display records, JUnit result and raw presentation samples.

The previous APK SHA-256 is
`7014e78cd0ca4980590511875b92d05df2d8c66de37d7c6a19683bfbdc4df855`,
with test APK
`0844ff434f0f2aaa7743323160db1e7ab909b448e62655d5e0c530b6b7d03622`.
It uses release Rust and nondebuggable, unminified white-box Android code,
not an R8 release. All three contacts pass the rate floor and miss the p99 limit.
FrameMetrics command issue p99 is 12.19–13.07 ms and GPU duration
11.52–19.21 ms; layout ≤0.548 ms and draw ≤0.418 ms. Shared renderer
CPU render/present p99 is 6.16–6.36 ms and owner-thread CPU 5.33–5.47 ms.
These CPU/HWUI proxies do not isolate a shared-renderer GPU pass. Thermal status
remained 0 and the app policy/display were 90 Hz. All four neighbours moved;
JUnit passed, the same Activity was retained, and Adaptive was restored OFF.
Raw evidence is in `artifacts/bubbles/web-current/native-release/`.

Current Android visual parity fixes were measured with APK
`c9ad05fde41bde88d63b5e0a972334af9a2d9dfa7f6cc90dad4f5b4b747329eb`
and test APK
`ab325b4472515ca0690ccd7ff6f1f6a35d03e7f692eb8db6c3ec6f1b24e6937d`.
This uses release Rust and nondebuggable, unminified white-box Android code,
not an R8 release. The same warmed photo/Fit/default-Low-glass workload gives:

| Current contact | Actual presents/s | p99 gap, ms |
| --- | --- | --- |
| 1 | 85.777264 | 22.326154 |
| 2 | 87.165186 | 22.328693 |
| 3 | 86.647279 | 22.338077 |

All contacts pass the 85.5 presents/s floor and **miss** the fixed 22.2 ms p99
limit. Every neighbor moves; resets remain outside motion, thermal status is 0
and contact display refresh is 90 Hz. The SF metadata includes 60 Hz during
settings/teardown outside contacts. The ready/go gate retained the same private
Activity. JUnit passed in 48.228 s. Source/binary hashes are in
`artifacts/bubble-parity-review/performance/source.json`; raw evidence is under
`/mnt/localssd/capycanvas2-bubble-parity-review/performance/android-mid/`.

## Combined layer drawer

Measured 2026-10-10 on Wacom MovinkPad 11 with a release Rust benchmark APK,
the 6000 × 4000 reference photo beneath one empty paint layer at Fit zoom,
default panel glass and thermal status 0 before and after motion. The device's
active display mode remains 60 Hz; these measurements do not meet the 90 Hz tier.
Each theme uses a priming gesture and three five-second runs.

Native OnDraw geometry identifies changing page or row positions, matched to
unique FrameMetrics window-vsync timestamps. Completed Properties transitions
alternate native footer taps every 250 ms. Each run has 19 complete motions;
intervals extend from the first departure through the actual opposite endpoint,
including stalled frames inside the motion. Stationary gaps between completed
motions are excluded. The container and both page offsets share one progress.

| Native motion | Moving window frames/s, three runs | Maximum interval p99 |
| --- | --- | --- |
| Properties, light | 59.70–59.71 | 16.86 ms |
| Properties, dark | 59.71 | 16.86 ms |
| Left swipe, light | 58.90–59.30 | 33.50 ms |
| Left swipe, dark | 59.30–59.50 | 16.82 ms |

A separate rapid-reversal diagnostic taps every 150 ms during the 200 ms slide.
Over those full windows, actual changing geometry increased from
21.5–23.4 to 42.7–43.9 updates/s after replacing per-frame render-owner queries
with shared stateless interpolation and removing an initial idle frame. The
final full-window p99 is 66.98–83.74 ms, including pauses before a reversed
motion starts. This stress diagnostic does not establish steady motion rate or
input-to-presentation latency.

Source is `e9c1c5cdb` plus the drawer port; the benchmark APK SHA-256 is
`49e29f3095f18b24e29d1912e76d93c61a31a21fe5d3beb5644049b92edaf757`.
Exact Kotlin, JNI and shared Rust hashes are in
`artifacts/layer-drawer-ports/android/final-native-interpolation-build.json`.
Raw geometry and endpoint segment timestamps are retained with
`motion-summary-final-interpolation.json`. Earlier window rates and a fixed
200 ms temporal mask remain diagnostics; neither qualifies completed motion.

## Selected-pixel previews

The 2026-10-09 diagnostic uses Wacom MovinkPad 11 at thermal status 0 before
and after three warmed 5 s gestures per mode, a 6000 × 4000 selected fill,
and the optional standby shader-readiness gate. Source is `43427c897` plus
`paint_transform.rs` SHA-256 `310a381396804f1f058b81cd521e3f02815d0eb0c64bbd0cb53b2db4e7a5ded3`;
benchmark APK SHA-256 `0a345b3e0bf4b591e2e2c4730e8172d011ab18c233c4e921d3a83b7f1bf788e3`.
Handle submissions are 60.03, 192.35 and 192.68/s; Distort submissions are
101.67, 191.57 and 189.87/s. `gpu_completed_hz` also counts retained Navigator
updates. UI FrameMetrics reports only bar recompositions here (4.5–5.3/s), not
presented canvas frames. This scenario does not load the supplied reference
photo, and the panel reports 60 Hz. These observations establish no 90 Hz target;
the reference-photo and presented-frame measurements remain unqualified.
Raw results are under `artifacts/release/v1.0.12/android-checks/selection-run1..3/`.

## Layer thumbnail selection

Layer thumbnail selection uses the Wacom MovinkPad 11 at thermal status 0,
a benchmark APK with release Rust based on `8f73b600d` plus isolated Android
outline drawing, and the 6000 × 4000 reference photo beneath an empty paint layer
with a mask, at Fit zoom and default panel glass. After one second of priming,
three five-second runs switch content/mask every 150 ms in dark theme, without
screen recording. Unique `FrameMetrics` window-vsync rates were 59.705, 59.706
and 59.706/s, with p99 gaps of 16.906, 16.875 and 16.799 ms and zero dropped
reports. These measure window cadence, not actual screen presentation. The panel
ran at 60 Hz, so the 90 Hz tier remains unqualified. Raw reports and APK hashes
are in `artifacts/android-border-performance/final-mid/`.

Layer swipe measurements use the Wacom MovinkPad 11 at thermal status 0, the
6000 × 4000 reference photo beneath one empty paint layer, Fit zoom and default
panel glass. Each host ran a priming gesture and three five-second moving
gestures. Android uses the benchmark APK with release Rust and native touch
input; its frame timestamps come from `FrameMetrics`. Web uses release Rust,
Chrome 137, injected pen input through DevTools and Chrome's
`AnimationFrame::Presentation` timestamps. The display presents at 60 Hz.
Raw frame data, Chrome traces and fixture details are in
`artifacts/swipe-alpha-lock/`; Android's repeatable entry point is
`AndroidTitleBarTest#layerSwipeFrameTiming` ([layer gesture checks](../ui/drag-and-reorder.md#required-validation-when-implementing)).

The Android relationship overlay was measured again on 2026-10-04 at thermal
status 0 before and after motion. The 6000 × 4000 photo had one clipped empty
paint layer and two attached adjustments, Gaussian Blur and Curves, at Fit zoom
with default panel glass. Three five-second native touch gestures after priming
produced 59.0, 58.8 and 59.4 fps. Frame interval p99 was 16.90, 16.80 and 16.80 ms;
`FrameMetrics.TOTAL_DURATION` p99 was 31.37, 36.11 and 29.51 ms. These are native
window frame metrics, not a scanout latency measurement. The active display mode
was 60 Hz, so this result does not meet the 90 fps tier target.

The benchmark APK contains release Rust and unminified Kotlin from `00b2d6e73`
plus the Android relationship port. APK SHA-256 is
`a3a6ebf01e59cc6c7f89b7538fd0eb2d355188cd79657c45c006d18b54db0e22`;
the JNI library SHA-256 is recorded with exact compiled source hashes in
`artifacts/layer-relationship-android/benchmark-build-final.json` and
`build-final-source-end.json`. Raw records and the three-run summary are in
`artifacts/layer-relationship-android/layer-swipe-{1,2,3}.json` and
`motion-summary.json`. This updates the Android result; the Web result above
retains its earlier workload and measurement date.

## Selected swatch comparison

Measured 2026-10-03 on the XP-Pen Magic Note Pad (MNP1095), at its default
90 Hz and thermal status 0. The benchmark APKs share the same Rust library;
the candidate adds Android stacking from the shared front-swatch field. Both
builds start from `62b01a884`. APK and native-library hashes and raw records are
in `artifacts/android-color-overlap/provenance.json` and `motion-summary.json`.

Three warmed five-second gestures per device use the existing color-panel
fixture and its small default document:

| Input | Before, UI frames/s | After, UI frames/s |
| --- | --- | --- |
| Mouse | 88.62–89.01 | 88.97–89.05 |
| Touch | 88.83–89.08 | 88.79–89.05 |

Both builds have FrameMetrics vsync-interval p95 of 11.15–11.19 ms and publish
no retained workspace snapshots or panel contents during the valid runs. The
first cold baseline run failed that retention assertion with two snapshots;
its record is retained separately. This comparison uses a non-reference device,
a small document and p95 rather than p99, so it does not qualify the 24 MP target.

## Language-change diagnostic

Measured on the Wacom MovinkPad 11 on 2026-10-02 with `19a086a37`, release Rust
in the unminified Android benchmark APK. The 6000 × 4000 Perceptual photo has an
empty drawing layer above it and visible Paper below. Navigator is open, panel
glass uses its default and Fit zoom is 15.99%. G-Pen uses 1536 px and pressure 1.
Three warmed five-second strokes per scenario follow an ellipse with screen
semiaxes 310 × 150 px; the whole brush footprint stays at least 46.9 px inside
the canvas. The priming stroke is undone. Thermal status is zero before and
after the runs.

| Same-build workload | Median fresh GPU updates/s (range) | Completion-gap p99 across runs |
| --- | ---: | ---: |
| Steady language | 55.40 (47.00–57.40) | 30.98–51.27 ms |
| Language requested halfway through the stroke | 56.80 (52.40–56.99) | 32.08–34.97 ms |

Preparation takes 8.81–11.23 ms. Publication waits for pen-up; pen-up to observed
published model takes 222.51–303.51 ms. The harness resumes input within
0.014–0.025 ms of observing publication. Consumed input to the first resumed
GPU submission takes 14.06–19.30 ms, and to completion 57.00–65.15 ms.

The 90/s and 22.2 ms criteria are not met. Overlapping run ranges and the slower
first steady run establish no improvement or regression. This compares two
scenarios in the candidate, not a previous revision. Synthetic owner replay
does not qualify OS input, display scanout or a real pen. Visible Paper also
differs from the official brush fixture, which hides it. UI publication frame
cadence remains unmeasured.

APK SHA-256 is
`3f7fe53170f5a8282b2766bd5cc828c6a9c971148956b76561809abf777a7553`.
Raw records are under `artifacts/localization-live-switching/android/viewport-tier/`;
`viewport-tier-language-summary.json` in its parent directory records the
samples, geometry, layers and publication/resume intervals.

## Spatial composition comparison

Measured on 2026-10-02 UTC on the Wacom MovinkPad 11, Mali-G57 MC2, with
release Rust in the benchmark APK. The baseline is `f820bb89c`; the optimized
build is based on `864629ed8`. Its APK SHA-256 is
`bbce2e5cb432c2155cfec07eb85c21ea190696dfd7813b6f9a48897e9e7ffd5f`.
The 6000 × 4000 reference photo has an empty paint layer above it; Navigator
and the filter properties are open, Stats is closed, and panel glass uses its
default. Gaussian slider gestures have one priming drag and three warmed
five-second moving drags per range and camera. Thermal status is zero before
and after every run. The measured sigma ranges are 2.6–4.9 document pixels
(small) and 14.2–16.6 (large). The physical surface is 2200 × 1440, with a
1150 × 1272 work area. The 50% camera is translated by (-341, -207); Fit is 17.25%.

| Gaussian workload | Before fresh canvas updates/s, median (range) | After fresh canvas updates/s, median (range) | GPU composition p50 before → after |
| --- | ---: | ---: | ---: |
| 50%, small radius | 0.40 (0.40–0.40) | 7.17 (7.17–7.18) | 1796.89 → 116.20 ms; 15.46× |
| 50%, large radius | 0.20 (0.20–0.20) | 4.56 (4.56–4.59) | 4209.94 → 195.17 ms; 21.57× |
| Fit, small radius | 37.34 (29.31–38.27) | 38.89 (38.50–43.64) | Not traced |
| Fit, large radius | 25.08 (24.52–25.31) | 26.12 (25.32–26.12) | Not traced |

Canvas rates count changed raster frames queued and GPU-completed within the
motion window. They are not presentation rates. UI rates come from
`FrameMetrics`, which also include controls moving while the canvas waits.
The two 50% ranges show 58.7–59.3/s and 40.3–41.8/s UI frames after optimization;
the baseline shows 57.1–57.7/s and 42.2–42.8/s. The display holds 60 Hz, and
neither range meets the 90 fps target. These results do not establish a soft
target waiver. A separate traced drag supplies the GPU medians; observations
are matched to raster frame IDs queued during motion, including timing counters
published after release. Baseline GPU samples are sparse (two small, one large)
because its full-image fallback takes seconds per update.

At 50%, the output window is 2560 × 1792 texels. The input window includes the
sum of the chain's declared sampling radii; global effects retain whole-image
dependencies. A successful standalone calibration measured both Gaussian
passes at sigma 3, 8 and 21 on a 2048² RGBA32Float image, with 512² scissor
passes, four warmups and 30 retained samples per direction and radius.
Interpolating those per-pixel costs at half the native radius, adding three
copy-equivalent composition operations and 10–20 ms for overview/mip work,
predicts 103–113 ms for the small range and 206–216 ms for the large range.
Measured composition is within about 12% of the corresponding predicted
speedups. The coefficients were measured independently of the slider journey.
This is an approximate cost model, not a bound on GPU scheduling contention.

The retained-photo controls use three warmed five-second native-input gestures:

| Control | Before | After |
| --- | ---: | ---: |
| Pan, completed canvas updates/s, median | 59.94 | 60.05 |
| Pan, completion gap p99, range | 17.46–17.58 ms | 18.79–19.28 ms |
| G-Pen 1536 px, fresh/input updates/s, median | 55.28 | 54.78 |
| G-Pen 1536 px, input completion gap p99, range | 29.84–32.07 ms | 30.98–34.40 ms |

The G-Pen path is a contained 310 × 150 px ellipse at 15.99% Fit, with 200 Hz
stylus input and 16 ms prediction. These controls show no material throughput
regression; the brush remains below its 90 updates/s guarantee. Pan records GPU
completion rather than scanout, so it does not qualify the display-paced target.
The final Fit medians are slightly higher. No separate ROI speedup is expected
when the whole photo is visible.

Raw runs, traces, calibration, cost model and validation logs are retained in
`artifacts/bounded-spatial-effects-results/`. The shared pixel oracle verifies
chained filters, masks, clipping, offscreen damage, both blend spaces and exact
refinement. The actual tablet viewport admits the 24 MP single-filter window
under the 608 MiB composition-cache limit; total renderer storage includes
additional source and paint allocations and is not bounded by that cache limit.

## Authored-model G-Pen comparison

Measured on 2026-10-04 UTC with clean `192601dac` (BUILD29) and the authored-model
candidate on that revision (BUILD32), candidate then baseline. Both benchmark
APKs use release Rust, the 6000 × 4000 tier photo, Linear blending, Navigator
open, Stats closed and default glass. The default solid fill is hidden. A priming
stroke is undone before three warmed ten-second strokes with 200 Hz injected
stylus input, pressure 1 and 16 ms prediction. Thermal status is zero before and
after. Fit is 15.9900%; the 310 × 150 px ellipse keeps the full 1536 px tip at
least 46.90 px inside the photo.

Rates count GPU-completed nonempty updates consuming fresh paint input inside
the contact. Response ends at completion-callback service, not physical pen
latency or presentation. No samples are discarded.

| Build / stroke | Fresh updates/s | Fresh gap p99, ms | Input→GPU response p99, ms | Owner CPU p95, ms |
| --- | ---: | ---: | ---: | ---: |
| Baseline 1 | 59.308 | 25.827 | 55.093 | 10.466 |
| Baseline 2 | 59.531 | 25.705 | 55.321 | 10.413 |
| Baseline 3 | 59.779 | 25.275 | 57.357 | 10.453 |
| Candidate 1 | 59.668 | 27.371 | 55.247 | 10.690 |
| Candidate 2 | 59.181 | 27.355 | 56.785 | 10.464 |
| Candidate 3 | 59.116 | 26.389 | 58.013 | 10.559 |

Both builds miss 90 fresh updates/s and the 22.2 ms gap limit. Throughput,
owner CPU p95 and callback wall p95 comparisons remain within 5%. Response p99
changes by +0.154 / +1.464 / +0.656 ms: the second stroke exceeds +1 ms, so
that common bound remains unresolved. Accounted renderer residency is identical
at 1466.523 MiB in every contact; each build retains 384 decoded source slots
before painting. Dynamic admission budgets differ and are recorded separately.

### Drawing in the middle of sixteen photo layers

The matched 1024 px workload has sixteen photos plus paint: seventeen visible
layers, with eight photos above and eight below the paint layer. Photo copies
have 35% opacity over the opaque base. Other settings match the guarantee run;
the nominal full-tip margin is 87.83 px.

| Build / stroke | Fresh updates/s | Fresh gap p99, ms | Input→GPU response p99, ms | Owner CPU p95, ms |
| --- | ---: | ---: | ---: | ---: |
| Baseline 1 | 73.771 | 19.981 | 42.142 | 10.568 |
| Baseline 2 | 75.047 | 18.207 | 40.515 | 10.714 |
| Baseline 3 | 75.068 | 20.832 | 47.270 | 10.512 |
| Candidate 1 | 74.733 | 18.784 | 40.246 | 10.273 |
| Candidate 2 | 74.790 | 18.871 | 41.009 | 10.726 |
| Candidate 3 | 75.449 | 18.465 | 39.904 | 10.371 |

Both builds miss 90 updates/s. Every pair meets the measured common throughput,
owner CPU and callback-wall p95 bounds; response p99 changes by
−1.896 / +0.494 / −7.366 ms. Accounted renderer residency is identical at
1709.094 MiB. These results supersede the older BUILD20 middle-layer comparison
for this workload; they do not clear the absolute rate miss or the guarantee
workload's response excess.

Residency boundaries meet the additional max(16 MiB, 5%) ceiling. Settled
allocator/RSS/high-water observations do not establish continuous memory peaks
or edit/undo/output lifetime. GPU execution p95 and presentation remain
unmeasured. Raw samples and analysis are under
`artifacts/format/m3-final-android-performance-38/movinkpad11/`; APK/source
provenance is under `artifacts/format/m3-baseline192-android-build-29/` and
`artifacts/format/m3-candidate192-android-build-32/`.
Baseline app SHA-256 is
`e7ddce0b37f254df4fcdee4c502bc2220c5a2f050e644060bc4a47a06067e429`;
candidate is `acccdc9d9464c2ca2db5fc3291dc252b7affe683ca9cadb7628ffef58863a51c`.
Older BUILD20 samples remain under `artifacts/format/m3-final-android-performance-20/`.

### Composition CPU trace

A separate matched sixteen-photo trace uses the same BUILD29/32 binaries and
three ten-second contacts. Full CPU traces contain no buffer overwrite or
kernel overruns. Matching raw begin events to scheduling threads avoids the
existing report's incorrect zero owner-CPU result. Candidate composition CPU
totals decrease by 383.051 ms across all contacts; per phase they decrease
4.8841 → 4.7554 ms (2.64%). Total callback CPU decreases 1.48%; independent
Android thread CPU decreases 1.69%. Publication adds 53.953 ms, largely inside
nested command-finish work, which must not be added twice.

The bounded GPU timing queue retains only 764/2052 baseline and 763/2024
candidate frame observations. Missing timings are not zero-cost frames. This
trace supports CPU attribution, not full GPU p95 or untraced tier qualification.
Exact joins, missing IDs and per-contact results are under
`artifacts/format/m3-mid-stack-trace-37/trace-diagnosis/`.

### Complete GPU timing diagnostic

A separate BUILD29/32 comparison uses six three-second contacts in the same
sixteen-photo middle-layer workload. Short contacts fit the existing GPU timing
queue: all 1,157 baseline and 1,162 candidate selected submissions have elapsed,
paint, prediction and composition timings. They do not satisfy the sustained
stroke duration required for tier qualification.

| Contact | GPU elapsed p95, ms, baseline → candidate | GPU elapsed p99, ms, baseline → candidate |
| --- | ---: | ---: |
| 1 | 17.903 → 17.743 | 23.696 → 22.720 |
| 2 | 18.677 → 17.905 | 25.848 → 22.846 |
| 3 | 17.955 → 17.847 | 26.066 → 21.994 |
| 4 | 18.418 → 17.581 | 25.683 → 22.169 |
| 5 | 18.038 → 17.934 | 25.839 → 18.950 |
| 6 | 17.744 → 18.401 | 26.269 → 26.895 |

Elapsed p95 improves in five contacts and rises 3.70% in the sixth. Paint p95
rises in five contacts, by at most 0.207 ms (4.04%). Individual phase tails
remain: composition p99 rises 1.346 ms in contact 1, and paint p99 rises
1.439 ms in contact 6. No contacts or tails are pooled away.

Settings and retained source residency match. Dynamic budgets differ; the
candidate starts with the GPU 1.30°C warmer, and per-frame dab counts vary.
Both runs report zero thermal and cooling status. Only baseline-first order
was measured. Contact 6 input-to-completion p99 rises 5.627 ms; different
input ages, GPU spans and completion service all contribute to the selected
observations, without establishing a causal matched-frame regression.
This diagnostic fills the timing-coverage gap for these short contacts; it
does not clear the sustained response failures, presentation or 90/s target.
Raw traces, complete ID joins, per-phase quantiles and limitations are in
`artifacts/format/m3-mid-gpu-trace-49/`.

## Layer color modes

Measured on 2026-10-04 at `de1159228`, release benchmark APK SHA-256
`fc0de7ee32ebbb9947803e461ca2bb436e07915019c2f82543cafcce8e5ea645`.
App sources match the implementation at `c92420837`.
The tier photo sits below one empty paint layer at Fit, with Perceptual blending,
pressure 1, 16 ms prediction, default display settings and panel glass, Stats
closed and thermal status 0 before and after each workload. Each mode uses one
priming gesture undone, followed by three five-second 200 Hz stylus ellipses.
The ellipse radii are 310 × 150 surface pixels at 15.99% Fit.

| Brush | Color mode | Canvas updates/s, median (range) | Fresh input updates/s, median (range) | Fresh completion-gap p99, range | Target |
| --- | --- | --- | --- | --- | --- |
| G-Pen 1536 px | Full color | 53.46 (53.36–53.51) | 53.46 (53.36–53.51) | 30.18–31.25 ms | **Not met** |
| G-Pen 1536 px | Grayscale | 53.39 (53.25–53.82) | 53.39 (53.25–53.82) | 29.86–30.44 ms | **Not met** |
| G-Pen 1536 px | Two-tone | 53.60 (53.15–53.72) | 53.60 (53.15–53.72) | 29.01–30.22 ms | **Not met** |
| Paintbrush 1024 px | Full color | 24.74 (24.73–24.93) | 24.74 (24.73–24.93) | 82.59–91.12 ms | **Not met** |
| Paintbrush 1024 px | Grayscale | 24.54 (24.33–24.73) | 24.54 (24.33–24.73) | 84.41–85.88 ms | **Not met** |
| Paintbrush 1024 px | Two-tone | 24.35 (24.35–24.37) | 24.35 (24.35–24.37) | 83.80–88.76 ms | **Not met** |
| Watercolor Wash 512 px | Full color | 0.60 (0.60–0.60) | 0.60 (0.60–0.60) | 1536.52–1726.83 ms | **Not met** |
| Watercolor Wash 512 px | Grayscale | 0.60 (0.60–0.60) | 0.60 (0.60–0.60) | 1587.10–1645.00 ms | **Not met** |
| Watercolor Wash 512 px | Two-tone | 0.60 (0.60–0.80) | 0.60 (0.60–0.80) | 1552.36–2601.22 ms | **Not met** |

These workloads miss the tier rate. Other brushes, layer-mode conversion latency,
and physical input-to-present latency remain unqualified. Raw runs, screenshots
and environment records are under `artifacts/layer-modes/mid-rebased/`;
the binary and source snapshot are under `artifacts/layer-modes/rebased-build/`.

## Brushes

Target: **90 completed updates/s** at the guaranteed size, on the 24 MP canvas.
Simple brushes are guaranteed through **1536 px**; complex and very complex
brushes retain their 1024 px and 512 px guarantees.

### Watercolor contact groups at 512 px

Matched CTK diagnostic on 2026-12-06, dense `4682e0e102` → sparse contact,
at 90 Hz and Fit on the 24 MP tier photo. Each ten-second stroke used 2,001
pen samples. GPU time is divided by committed dabs. The separate query-disabled
runs count GPU completions that first show a larger painted prefix of the current
stroke. The gap column gives the worst run’s p99. Both brushes still miss the
90 updates/s target. Each diagnostic started on a fresh document. The qualification
recipe also calls for a priming stroke followed by Undo.
Three detailed and three query-disabled strokes were measured for each brush on each arm.
[Device measurements](../../artifacts/watercolor-v91/prod/opt-phase2-device/draw-comparison.tsv)
and [completion receipts](../../artifacts/watercolor-v91/prod/opt-phase2-device/completion-comparison.tsv).

| Brush at 512 px | Contact GPU ms/dab | New stroke-prefix completions/s | Gap p99 ms |
|---|---:|---:|---:|
| Round Wash | 26.66 → 13.59 | 0.90 → 1.40 | 1,722 → 1,160 |
| Wet Watercolor | 27.25 → 13.68 | 0.90 → 1.33 | 1,778 → 1,142 |

### Watercolor ridge and bristle displacement at 512 px

Contact GPU milliseconds per committed dab at Fit on the tier photo, pooled over
three ten-second CTK strokes per brush. Parentheses give the range across the
three trials.

| Brush | Phase 2 | With the skip |
| --- | ---: | ---: |
| Round Wash | 13.20 (12.89–13.35) | 11.84 (11.80–11.91) |
| Wet Watercolor | 13.48 (13.42–13.56) | 10.72 (10.65–10.77) |

### Watercolor bake and composition at 512 px

Measured 2026-12-06 with three ten-second strokes per arm at Fit on the tier photo, compared with
`4369bc4dee`. GPU time includes work between surface draws. Separate
runs with timestamp queries disabled count completed updates that show more
of the current stroke. Both brushes remain below 90 updates/s. These
fresh-document measurements omit the qualification recipe’s priming stroke and Undo.
[Tablet measurements](../../artifacts/watercolor-v91/prod/opt-phase4-device/page-spread.tsv) and
[completion receipts](../../artifacts/watercolor-v91/prod/opt-phase4-device/quiet-pooled.tsv).

| Brush | Bake and reach, GPU ms/draw | Composition, GPU ms/draw | Completed updates/s |
| --- | ---: | ---: | ---: |
| Round Wash | 14.50 → 11.72 | 20.17 → 18.21 | 1.60 → 1.60 |
| Wet Watercolor | 13.27 → 12.06 | 18.99 → 19.05 | 1.60 → 1.53 |

After the first second, both brushes completed 1.33 updates/s on both builds.
One detailed Round Wash trial had a 7.3 s gap between renderer attempts.
The reported pool includes it. The matched one-dab pose also reduced bake time.

### Watercolor dabs joined within a cell

Measured 2026-12-06 with three quiet trials per row against `2d056f1e4d`, counting
updates that add GPU dabs of the current stroke while the pen is down. Dabs that
advance less than one simulation cell on a straight steady run now reach the GPU
as one swept dab, so small brushes no longer queue hundreds of dabs per frame.
Brushes whose spacing exceeds a cell are unchanged. The ten-second Detail Round
stroke still needs per-frame batching.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/M1/report.md).

| Stroke | Completed updates/s | Pen-up lag, document px p50 |
| --- | ---: | ---: |
| Detail Round 32 px, R5 scene strokes | 39.0 → 114.0 | 72 → 1 |
| Detail Round 20 px, ten-second tier stroke | 0.80 → 3.30 | — |
| Round Wash 512 px, ten-second tier stroke | 1.50 → 1.50 | — |
| Owner diagonal 479 px | 1.09 → 1.09 | — |
| Owner scrub 396 px | 2.25 → 2.00 | — |

### Broad Watercolor dabs joined over a quarter width

Measured 2026-12-06 with three quiet trials per row against `b87d2249ee`, counting
updates that add GPU dabs of the current stroke while the pen is down. A broad
brush now joins dabs over up to a quarter of its narrowest half-width, within the
same straight, steady-run and four-sample limits. Contact GPU time per draw fell
55% for the Round Wash and 63% for the owner diagonal on TCL TAB 11 Gen 2.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/M2/report.md).

| Stroke | Completed updates/s |
| --- | ---: |
| Round Wash 512 px, ten-second tier stroke | 1.60 → 2.90 |
| Owner diagonal 479 px | 1.09 → 2.95 |
| Owner scrub 396 px | 2.00 → 20.0 |
| Detail Round 32 px, R5 scene strokes | 112.1 → 111.8 |
| Detail Round 20 px, ten-second tier stroke | 3.50 → 3.40 |

### Lighter Fit output

Measured 2026-12-07 on MovinkPad 11 against `55644299e6`, with one paired quiet trial
per row and the same completed-update count. Fit drops:
- the unused next mip;
- the hidden Navigator;
- full-float display windows over plain Paper.

Watercolor stays on 4 px cells here.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/U2e/report.md).

| Stroke | Completed updates/s |
| --- | ---: |
| Round Wash 512 px, ten-second tier stroke | 2.30 → 2.30 |
| Owner diagonal 479 px | 1.24 → 1.40 |
| Owner scrub 396 px | 6.25 → 6.00 |
| Detail Round 32 px, R5 scene strokes | 88.5 → 120.7 |
| Detail Round 20 px, ten-second tier stroke | 1.90 → 2.10 |

### Watercolor contact culled to the brush

Measured 2026-12-07 on MovinkPad 11 against `f203ca206e`, with one paired quiet trial per
row and the same completed-update count. Contact covers the brush's oriented body, halo
blocks without free water skip the exchange, and displacement runs over compact lists.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/U3-regate/report.md).

| Stroke | Completed updates/s |
| --- | ---: |
| Round Wash 512 px, ten-second tier stroke | 2.20 → 3.70 |
| Owner diagonal 479 px | 1.71 → 3.88 |
| Owner scrub 396 px | 8.25 → 12.74 |
| Detail Round 32 px, R5 scene strokes | 139.1 → 140.1 |

### Watercolor spans without per-span allocation

Measured 2026-12-07 on MovinkPad 11 against the culled contact above, with one paired quiet
trial per row and the same completed-update count.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/U4a/report.md).

| Stroke | Completed updates/s |
| --- | ---: |
| Detail Round 32 px, R5 scene strokes | 139.9 → 147.2 |
| Detail Round 20 px, ten-second tier stroke | 2.60 → 3.70 |

### Small Watercolor spans solved per frame

Measured 2026-12-07 on MovinkPad 11 against `822bfe015d`, with one paired quiet trial per row
and the same completed-update count, on the solver before its uniformity fixes. Those fixes
cost about 1% on TCL TAB 11 Gen 2.
[Tablet A/B](../../artifacts/watercolor-v91/prod/tcl8-bench/U4b/report.md).

| Stroke | Completed updates/s |
| --- | ---: |
| Detail Round 32 px, R5 scene strokes | 146.7 → 147.5 |
| Detail Round 20 px, ten-second tier stroke | 3.60 → 8.30 |

### Thin contacts and brush readiness

Measured 2026-11-04 UTC: `b1b02aebb` → `20da05962` on MovinkPad 11, 6000 × 4000. One
ABBA block, two independent processes per arm, three warmed ten-second constant-pressure
contacts per process. Full descriptive intervals and per-run details are in the
[campaign report](../../artifacts/pencil-speed/report.local.md).

P/C/U/F classify preview cost, committed cost, pooled completed-update rate and pooled
fresh-gap p99. N means no evidence of regression under the MAIN-only noise rule; I is
inconclusive; R is regression. Fresh-rate ranges and worst-contact gaps are separate
observations. GPU costs and noise decisions do not establish sustained frame capacity.

| Row | Preview ms/update | Committed ms/unique dab | Completed updates/s | Fresh completions/s range | Worst contact fresh-gap p99 ms | P/C/U/F |
| --- | --- | --- | --- | --- | --- | --- |
| Pencil 9 | 3.668→1.447 (-60.5%) | 0.3733→0.0982 (-73.7%) | 156.37→192.71 | 153.45–156.14→184.24–187.42 | 11.80→13.24 | N/N/N/I |
| Pencil 16 | 2.661→1.635 (-38.5%) | 0.3002→0.1564 (-47.9%) | 175.86→189.31 | 170.93–173.83→183.36–186.24 | 13.19→11.88 | N/N/N/N |
| Pencil 24 | 1.757→1.256 (-28.5%) | 0.0651→0.0613 (-5.8%) | 188.12→192.04 | 181.86–183.49→185.21–187.43 | 12.30→12.59 | N/N/N/N |
| Pencil 36 | 0.901→0.901 (+0.0%) | 0.0704→0.0684 (-2.8%) | 191.67→189.81 | 185.36–189.47→183.86–188.29 | 12.23→12.29 | I/N/N/N |
| Pencil 64 | 1.065→1.019 (-4.3%) | 0.1258→0.1221 (-2.9%) | 188.96→186.43 | 182.92–186.04→179.08–184.94 | 12.09→11.84 | N/N/I/N |
| Pencil 100 | 1.238→1.216 (-1.7%) | 0.2211→0.2218 (+0.3%) | 181.39→180.20 | 176.26–179.73→176.36–179.46 | 11.97→11.66 | N/N/I/N |
| Pencil 1024 | 12.901→12.936 (+0.3%) | 7.0227→7.0115 (-0.2%) | 16.18→16.01 | 15.78–16.59→15.87–16.17 | 97.28→88.54 | N/N/N/N |
| Charcoal 24 | 2.212→1.450 (-34.5%) | 0.0596→0.0511 (-14.3%) | 185.59→190.21 | 180.16–183.02→183.36–186.43 | 11.99→12.72 | N/N/N/I |
| Charcoal 48 | 0.929→0.907 (-2.3%) | 0.0742→0.0744 (+0.3%) | 190.93→191.28 | 184.89–188.55→185.67–189.11 | 11.90→12.16 | N/N/N/N |
| Chalk default | 0.972→0.994 (+2.3%) | 0.0600→0.0608 (+1.4%) | 194.74→193.46 | 184.94–189.26→186.33–189.88 | 12.83→12.49 | I/I/N/N |
| Pastel 64 | 1.285→1.293 (+0.6%) | 0.1544→0.1589 (+2.9%) | 185.68→185.14 | 180.35–183.47→180.46–184.18 | 12.22→11.70 | N/R/I/N |

Pastel 64's separate committed-cost recheck was 0.155788→0.157377 ms/dab,
+1.02% [−0.08%,+2.16%], within the MAIN-only noise band. Exact reachable kernels
were selected throughout; the initial +2.9% observation is recorded as noise.
Both blocks remain in the campaign report.

Shared fresh-completion gap misses against the two-frame budget: Pencil 1024
(97.28→88.54 ms). These remain pre-existing target misses, separate from the matched
noise decisions.

Initial brush preparation latency diagnostic, measured 2026-11-04 UTC: `prepare_startup`→`brush_ready`
in a headless renderer on a 1024 × 1024 drawing, `0d88005c8` → one kernel per tip class. Medians use
four fresh processes per arm in ABBA order. Required-kernel readiness can precede exact-variant warming.

| Preset | Control→candidate ms |
| --- | --- |
| Pencil 9 | 3033.8→2919.0 |
| Pencil 36 | 3567.1→3006.8 |
| Charcoal | 3590.8→3014.2 |
| Chalk | 3274.3→2625.2 |

Completed GPU updates and actual display presentations are separate; presentation
correspondence and individual contacts remain in the final campaign artifacts. OEM
driver caches are uncontrolled.

### JNI cleanup comparison

Measured on 2026-09-30 on the MovinkPad 11: 6000 × 4000, G-Pen 1024 px at Fit,
default workspace with Navigator, prediction enabled and OS-injected 240 Hz input.
Each batch contains three warmed five-second strokes; batches alternate builds.
Baseline source is `c993253ca`, APK SHA-256
`a59fa1c30bf260f8edec0bbf0354bfd342d55f9ba2eaab6a55e0ee717342072b`.
The JNI cleanup builds on `829f1e223`, APK SHA-256
`3a05ab028cc7bafb409313ad23741c403b643c277dfc235a4f2fb30194599e24`.

| Metric | Baseline | JNI cleanup | Repeated baseline | Repeated cleanup |
| --- | ---: | ---: | ---: | ---: |
| Median fresh completed canvas updates/s | 166.1 | 164.4 | 166.2 | 165.7 |
| Median per-run p99 fresh completion gap | 14.92 ms | 14.98 ms | 14.74 ms | 14.71 ms |
| Input to GPU completion p99 | 28.01 ms | 27.97 ms | 27.82 ms | 27.48 ms |
| Owner CPU p99 | 6.20 ms | 6.01 ms | 6.08 ms | 5.95 ms |

Individual rates overlap: baseline 163.2–169.6 and cleanup 164.1–170.0 updates/s.
This empty-canvas 1024 px workload meets the 90 updates/s and 22.2 ms gap criteria;
the 1536 px guarantee and display-paced motion need their own measurements.

### Shared geometry comparison on Huion

Measured on 2026-09-30 on Huion KP1202: 4248 × 2832, 512 px watercolor brushes,
Fit, 100 × 70 px ellipse, 16 ms prediction, Stats closed and 200 Hz stylus input.
Each alternating batch contains three warmed ten-second strokes. Baseline
source is `5b514bbd`; benchmark APK SHA-256
`f14abb270b0e3a654de9a22cacb6b8f568def358ecab7b30809cdded21fe2944`.
The shared geometry/comment cleanup APK SHA-256 is
`84a27bef3875899f1eea4ad38e894489e83ba7d20d74d48b39d342fe249e077a`.
Both APKs have identical Java code and startup profiles.

| Metric | Before | After | Repeated before | Repeated after |
| --- | ---: | ---: | ---: | ---: |
| Watercolor Wash, median fresh updates/s | 3.80 | 3.69 | 3.60 | 3.80 |
| Watercolor Wash, median completion gap p99 | 461.3 ms | 471.2 ms | 470.3 ms | 433.5 ms |
| Wet Watercolor, median fresh updates/s | 4.19 | 3.99 | 4.09 | 3.99 |
| Wet Watercolor, median completion gap p99 | 407.0 ms | 482.2 ms | 451.9 ms | 459.3 ms |

Run ranges overlap; the samples do not establish a throughput change. This
12 MP comparison on Huion does not qualify the 24 MP reference-tier targets.
Reports: `artifacts/simplification-cleanup/performance/m28/`.

### Fine dry completion filter

Measured 2026-11-02 against `1e7fc12fa`, using one candidate commit for both
APKs and restoring only the two fine WGSL files for the control. Optimized
release diagnostic APKs use identical compile timing hooks. The 6000 × 4000
tier photo is at Fit, tilt 45°,
factory density/font and 60 Hz, thermal 0. ABBA has three six-second contacts
per block; rates are medians of six contacts per arm, gaps the worst fresh
completion P99. These count completed GPU updates, not scanout.

| Brush | Completed updates/s, main → G3B | Fresh updates/s, main → G3B | Worst fresh gap P99, ms, main → G3B |
| --- | ---: | ---: | ---: |
| Pencil 9 | 313.552 → 314.151 | 197.526 → 197.398 | 9.999 → 9.829 |
| Charcoal 24 | 309.152 → 310.717 | 197.404 → 197.457 | 9.016 → 9.087 |
| Pencil 1024 | 69.553 → 69.691 | 69.553 → 69.691 | 26.115 → 25.839 |

All completed/fresh contact ranges overlap; no separated throughput regression
is observed. Pencil 1024 retains the shared 90/s and 22.222 ms miss. The
60 Hz display does not qualify 90 Hz presentation.
Startup timing, CPU quantiles, temporal pairs and cleanup are in
[the gate report](../../artifacts/warp-fine-kernel/phase9.local.md).

### Dry-media contact model

Measured on 2026-10-17 UTC with dry kernels specialized to normal blending and
zoomed-out dry relief previews evaluated at display resolution, applied to the
control `c674ee521`. The builds alternate for two passes each with the contained
45° profile described below; the Smoothing 100% row sets Curve fit to its
maximum, which lengthens the predicted tail. Optimized APK SHA-256
`1c8474b097ad06cff2f84aff7eee75be6025f09a739187344eddfc823c097a1f`, control
`4159a2cb7a267538ee3a0ac46d5bc8830686e04e70c07e69629e7b12a755f3ed`. Thermal
status was zero in every record. Ranges cover all six contacts; gaps are the
worst per-contact p99 between fresh completions.

| Brush and Size | Before completed updates/s | After completed updates/s | After fresh input updates/s | After worst fresh p99 gap | After input-to-GPU p99 | 90/s, 22.2 ms fresh profile |
| --- | --- | --- | --- | --- | --- | --- |
| Pencil 1536 px | 41.98–42.71 | 123.82–124.82 | 123.49–124.82 | 18.67 ms | 35.88–38.56 ms | Meets |
| Pointy Pencil 1536 px | 48.34–49.42 | 136.17–137.53 | 136.17–137.20 | 15.57 ms | 31.84–33.59 ms | Meets |
| Charcoal 1536 px | 41.26–42.05 | 123.05–124.06 | 122.88–123.90 | 18.58 ms | 36.78–41.75 ms | Meets |
| Pastel Block 1024 px | 62.79–63.35 | 161.82–164.46 | 160.32–162.29 | 13.12 ms | 27.89–38.39 ms | Meets |
| Pencil 1536 px, Smoothing 100% | 35.09–35.93 | 109.49–114.83 | 109.32–114.67 | 18.18 ms | 37.21–48.83 ms | Meets |

First selection after clearing app data (`--probe-presets 2,25,6`, three runs)
takes Pencil 1.22 → 0.89 s, Pointy Pencil 0.94 → 0.62 s and Chalk 0.72 → 0.95 s;
Chalk's background compile order varies between runs. Raw runs are under
`artifacts/dry-preview-speed/movinkpad11/`. The earlier 2026-10-17 rows below
measure the previous build.

Measured on 2026-10-17 UTC with the one-kernel dry evaluator, two fine-tip
nodes from 4 px minor radius, Curve fit vertices bounded by 1% of the contact
radius and five-point Gauss–Legendre for short segments, applied to the control
`1300ba9f2`. The builds alternate for
two passes each with the profile described below, and ranges cover all six
contacts. Optimized APK SHA-256
`c8db6e1f2a909dea4f5d2b1266066d5c59bc6eb99c1ec9785adb4c24685c56c9`, control
`3a7340bdd1fdf0fc9d78f50c5cca810bd5c9226d9d066e6edb1abe5263439b4d`. Thermal
status was zero at every install. Gaps are the worst per-contact p99 between
fresh completions.

| Brush and Size | Before completed updates/s | After completed updates/s | After fresh input updates/s | After worst fresh p99 gap | After input-to-GPU p99 | 90/s, 22.2 ms fresh profile |
| --- | --- | --- | --- | --- | --- | --- |
| Pencil 1536 px | 25.59–26.31 | 38.27–39.08 | 38.27–39.08 | 35.13 ms | 88.79–89.83 ms | **Not met** |
| Pointy Pencil 1536 px | 33.74–34.30 | 43.24–43.93 | 43.08–43.93 | 30.66 ms | 77.57–79.35 ms | **Not met** |
| Charcoal 1536 px | 24.60–24.97 | 37.92–38.29 | 37.92–38.29 | 36.18 ms | 89.85–92.88 ms | **Not met** |
| Pastel Block 1024 px | 52.24–53.12 | 59.75–60.51 | 59.75–60.51 | 25.42 ms | 64.40–66.71 ms | **Not met** |

Selecting a brush after clearing app data (`--probe-presets 2,25,6`, three runs)
takes Pencil 4.31 → 1.22 s, Pointy Pencil 3.93 → 0.95 s and Chalk 1.98 → 0.79 s;
a 36 px size change then takes 1.69 s → 82 ms. Raw runs are under
`artifacts/dry-kernel-merge/movinkpad11/`, beside the summary script and the
benchmark wrapper that passes tilt and opacity. The 2026-10-13 rows below
measure the earlier build.

Measured on 2026-10-13 (UTC), with the final dry defaults, unified contact loop
and compile-time aggregate specialization based on `cbc74b304`.
Frozen source SHA-256 `04adb5a414d5fee9148980b56487e9d211e1dcb7b497185ee8faab955f287eda`;
optimized APK `66f517b7c867a83caee591780226ff36591bf246bb3b3fd6ba04ccd7239d6020`,
JNI `7de0e1d01ae832bcb4bd91b0ed7157052f24d3668439edbdc299c50d54c7e49b`.
The production portions of the three renderer files restored for aggregate
specialization match production; later differences are test assertions and trailing
WGSL whitespace. The matched dynamic-aggregate
comparison uses APK `a144b7dc328d9861481901cb650977670bf9f02c7737ca5689298ed06165b36a`;
it has the same contact equations, current defaults and Curve fit input code.

Both use the tier photo at Fit, one empty Full color paint layer above it,
Navigator open, Stats closed and 16 ms prediction. Each warmed profile has three
six-second 200 Hz stylus contacts at physical pressure one, 45° tilt and a
contained 60 × 10 surface-pixel ellipse. All before/after thermal records are zero.
Size is the full-pressure long axis at the writing pose. Strength, Opacity and
Texture strength are 100%; Material hardness is Pencil 90%, Pointy 95%, Charcoal
55% and Pastel 50%. Smoothing retains its default 6%. Pressure balance is absent.
The calibrated Pencil and Pointy pressure gains are 0.7.

| Brush and Size | Dynamic aggregate fresh updates/s | Current completed canvas updates/s | Current fresh input updates/s | Current worst fresh p99 gap | Current input-to-GPU p99 | 90/s, 22.2 ms fresh profile |
| --- | --- | --- | --- | --- | --- | --- |
| Pencil 1536 px | 20.79–21.60 | 26.28–26.29 | 26.28–26.29 | 52.90 ms | 133.43–133.95 ms | **Not met** |
| Pointy Pencil 1536 px | 25.59–25.92 | 33.74–34.22 | 33.74–34.22 | 38.41 ms | 102.76–104.51 ms | **Not met** |
| Charcoal 1536 px | 20.12–20.30 | 24.93–25.31 | 24.93–25.31 | 55.03 ms | 139.94–141.02 ms | **Not met** |
| Pastel Block 1024 px | 44.03–44.41 | 51.93–52.17 | 51.93–52.17 | 24.83 ms | 67.19–70.18 ms | **Not met** |

Fresh input throughput counts the first GPU completion consuming a new input;
completed canvas throughput also includes prediction/refinement completions.
Input-to-GPU observations include completion polling and do not measure physical
scanout. Compile-time aggregate specialization improves these matched profiles,
but all four still miss rate and gap.
Earlier `611578d3` and `fcb19ecf` results use different defaults and remain
historical comparisons, not qualification of this build.

A separate same-APK Pencil 1536 px diagnostic changes only native Smoothing
to 0% before three measured contacts. Every post-contact state verifies zero;
the default 6% setup snapshot remains preserved. It completes 50.91–51.63 fresh
updates/s with worst fresh gap 29.53 ms and input-to-GPU p99
73.36–76.32 ms. This isolates a substantial Curve fit cost but
still misses the nominal rate and gap; the qualification rows keep 6%.

Brief visual-only replays on the dynamic-aggregate comparison build cover
Shading Pencil Size 24.615 px, Chalk 19.870 px and Crayon 12.308 px at 45°,
Strength 100% and actual physical pressure 0.1–1.0. Each has one two-second
contact and a retained screenshot; these do not qualify nominal tier sizes or
sustained frame rates. Other tilts and partial Opacity remain unmeasured.
Raw current profiles, matched controls, diagnostic captures and source/binary
proof are under `artifacts/dry-defaults-final/midtop/`.

### Retained-photo brush measurements

Except for G-Pen and the current dry-media rows, measured on 2026-09-27 at `be5a7c38` with the [brush benchmark](measuring.md#how-to-measure). Each result is three 10 s strokes of a 200 Hz stylus ellipse at Fit zoom, at pressure 1 with 16 ms prediction, painting into an empty layer above the photo. The measured value is the median of the three strokes' completed updates per second, followed by the range across strokes. The gap is the interval between update starts. A brush meets its target when the median reaches it and the gap p99 is at most two frame budgets. The ellipse is 520 × 299 px at 16.0% zoom.

Multiply Glaze was measured on 2026-10-19 with the same profile, using a release benchmark build of `66c1142ee`, which runs every material brush as compute kernels; its gap is the completion-gap p99. The measured very complex rows were recorded on 2026-10-20 with the same profile, using a release benchmark build of the blender suite on `13bec703f`. The Smudge, Natural Blender, Soft, Blur, Bristle, Grainy, Blending Knife, Blending Stump and Tissue rows were measured again on 2026-10-20 at `68012f20a`, after [paper-aware blending](../history/brushes/paper-aware-blenders.md): six runs from two candidate sets interleaved with a control of the previous `main` (three runs for the new presets). The control completed Smudge 8.3, Natural Blender 1.9, Soft 7.5, Blur 9.1, Bristle 9.0, Grainy 4.9 and Blending Knife 1.1 updates/s. Every one of them is past the tier's GPU capacity at this size, so the backlog grows through each stroke. Comb and Sharpen skip most of their work on the empty layer, so painted layers cost them more. The Blending Knife's and Natural Blender's elongated tips are four and 1.6 times a round tip's area at 512 px.

Marker, Paintbrush, Textured Flat, Dry Scumble and Transparent Glaze were measured on 2026-10-21 after Uniform contacts stopped counting the pose they share twice ([paint state](../reference/painterly-paint-state.md)): six strokes from two candidate sets interleaved with a control of the previous `main` (`c12ec63d2`), which completed Marker 18.32, Paintbrush 14.78, Textured Flat 16.13, Dry Scumble 3.80 and Transparent Glaze 5.49 updates/s. The control's strokes sped up after a lap or two, once the doubled coats brought the ellipse to full coverage and its pixels skipped their contacts. Each pass now lays one coat, so a pixel the ellipse crosses again costs as much as on its first pass.

Liquify uses the separate Photo-layer profile below. Its measurements deform
the photo itself; the reference tablet's 90 Hz mode was verified before the runs.

The older 2048 px simple-brush rows are above the 1536 px guarantee and do not
classify performance at the guaranteed size. G-Pen, Pencil, Pointy Pencil, Charcoal, Eraser and Block Eraser have current 1536 px measurements; the remaining
simple brushes retain unqualified rows.

| Brush (id) | Class | Size | Measured | Status |
| --- | --- | --- | --- | --- |
| G-Pen (1) | Simple | 1536 px | 31.10 (30.89–31.12) fresh input-attributed updates/s; completion-gap p99 43.04–46.58 ms | **Not met**; [current controls](#brush-and-pending-filter-controls) |
| G-Pen (1), laid pose skipped | Simple | 1536 px | 28.2 → 65.8 fresh updates/s; gap p99 50.8 → 25.8 ms, same change and runs as the Eraser | **Not met** |
| G-Pen (1), brush controls | Simple | 1536 px | 75.36–75.54 fresh updates/s; fresh gap p99 ≤20.13 ms, contained 60 × 10 path | **Rate not met**; [earlier controls](#dry-media-contact-model) |
| Rough G-Pen (28) | Simple | 2048 px | 12.2 updates/s (12.0–12.2); gap p99 152.2 ms | 1536 px unmeasured |
| Calligraphy Pen (29) | Simple | 2048 px | 35.2 updates/s (35.1–35.3); gap p99 73.2 ms | 1536 px unmeasured |
| Antique Pen (30) | Simple | 2048 px | 16.2 updates/s (16.0–16.3); gap p99 171.2 ms | 1536 px unmeasured |
| Realistic Pen (31) | Simple | 2048 px | 13.4 updates/s (13.4–13.5); gap p99 131.6 ms | 1536 px unmeasured |
| Wet Ink (32) | Simple | 2048 px | 11.0 updates/s (10.9–11.1); gap p99 168.6 ms | 1536 px unmeasured |
| Pencil (2) | Simple | 1536 px | 26.28–26.29 fresh updates/s; fresh gap p99 ≤52.90 ms | **Not met**; [dry media](#dry-media-contact-model) |
| Pointy Pencil (25) | Simple | 1536 px | 33.74–34.22 fresh updates/s; fresh gap p99 ≤38.41 ms | **Not met**; [dry media](#dry-media-contact-model) |
| Shading Pencil (26) | Simple | 1536 px | Current contact model unmeasured | Unqualified; [dry media](#dry-media-contact-model) |
| Charcoal (27) | Simple | 1536 px | 24.93–25.31 fresh updates/s; fresh gap p99 ≤55.03 ms | **Not met**; [dry media](#dry-media-contact-model) |
| Chalk (6) | Simple | 1536 px | Current contact model unmeasured | Unqualified; [dry media](#dry-media-contact-model) |
| Crayon (43) | Simple | 1536 px | Current contact model unmeasured | Unqualified; [dry media](#dry-media-contact-model) |
| Eraser (3) | Simple | 1536 px | 27.7 → 59.1 fresh updates/s; gap p99 48.3 → 28.4 ms, when swept contacts stopped redrawing what their start pose already laid (2026-12-24, ABBA, 6000 × 4000 photo at Fit, 240 Hz pen tilted 35°, pressure 0.4–0.9); as stamps it ran at 37.5. At 400 px, before that change: 83.2; gap p99 20.9 ms | **Not met** |
| Block Eraser (141) | Simple | 1536 px | 49.1 → 62.5 fresh updates/s; gap p99 30.4 → 25.6 ms, same change and runs as the Eraser (2.4:1 tip) | **Not met** |
| Airbrush (5) | Simple | 2048 px | 9.7 updates/s (9.7–9.9); gap p99 135.9 ms | 1536 px unmeasured |
| Marker (7) | Complex | 1024 px | 8.74 updates/s (8.58–9.09); gap p99 297.8 ms | **Not met** |
| Blotty Pen (33) | Complex | 1024 px | 20.1 updates/s (19.9–20.2); gap p99 90.2 ms | **Not met** |
| Realistic Brushed Ink (34) | Complex | 1024 px | 19.6 updates/s (19.5–19.6); gap p99 136.3 ms | **Not met** |
| Pastel Block (17) | Complex | 1024 px | 51.93–52.17 fresh updates/s; fresh gap p99 ≤24.83 ms | **Not met**; [dry media](#dry-media-contact-model) |
| Paintbrush (4) | Complex | 1024 px | 5.19 updates/s (5.09–5.29); completion-gap p99 380.7 ms | **Not met**; [layer color modes](#layer-color-modes) |
| Textured Flat (15) | Complex | 1024 px | 5.99 updates/s (5.60–6.19); gap p99 524.3 ms | **Not met** |
| Dry Scumble (16) | Complex | 1024 px | 3.44 updates/s (3.39–3.59); gap p99 537.1 ms | **Not met** |
| Transparent Glaze (18) | Complex | 1024 px | 4.94 updates/s (4.79–5.09); gap p99 523.8 ms | **Not met** |
| Multiply Glaze (14) | Complex | 1024 px | 12.1 updates/s (11.9–12.3); input 12.1/s; completion-gap p99 112.0 ms | **Not met** |
| Dual Texture (9) | Complex | 1024 px | 6.2 updates/s (6.2–6.2); gap p99 201.8 ms | **Not met** |
| Spray (8) | Complex | 1024 px | 5.9 updates/s (5.5–6.5); gap p99 266.9 ms | **Not met** |
| Kneaded Eraser (142) | Complex | 1024 px | 25.5 fresh updates/s; gap p99 69.2 ms (2026-12-24, 6000 × 4000 photo at Fit, 240 Hz pen tilted 35°, pressure 0.4–0.9; Thrumpton in the same run: 58.2, gap p99 23.9 ms). At its default 120 px: 84.5; gap p99 20.5 ms | **Not met** |
| Scrape (144) | Complex | 1024 px | 28.9 fresh updates/s; gap p99 47.2 ms, same run as the Kneaded Eraser. At its default 90 px: 73.1; gap p99 26.6 ms | **Not met** |
| Torn Paper (145) | Complex | 1024 px | 22.0 fresh updates/s; gap p99 63.0 ms, same run as the Kneaded Eraser. At its default 160 px: 71.8; gap p99 29.4 ms | **Not met** |
| Paper Towel (146) | Complex | 1024 px | 20.1 fresh updates/s; gap p99 64.5 ms, same run as the Kneaded Eraser. At its default 180 px: 70.6; gap p99 27.7 ms | **Not met** |
| Opaque Gouache (19) | Very complex | 512 px | 1.9 updates/s (1.9–1.9); input 2.1/s; completion-gap p99 978.2 ms | **Not met** |
| Watercolor Wash (20) | Very complex | 512 px | 2026-11-29, `8d35eb815` → `7aab8c416`, 24 MP Fit: 1.50 → 53.17 updates/s (52.82–53.56); input 1.50 → 53.17/s; completion-gap p99 879.1 → 36.9 ms; post-lift observed buffer cadence 1.73 → 54.5/s, p99 770.3 → 312.6 ms; 2026-11-30, `b7ce9be8b` → `60dc71886`: post-lift first 6 s buffer cadence 59.7 → 65.8/s, p99 66.9 → 44.6 ms; 2026-11-29–30, `0894ce10f` → `ca4f0b320`: 52.43 → 52.66 updates/s (52.43–52.85 → 52.52–53.15), input 52.43 → 52.66/s, completion-gap p99 45.28 → 44.55 ms; post-lift observed buffer cadence 54.76 → 58.07/s, p99 301.40 → 55.83 ms | Contact and post-lift **not met**; shared miss with main; no regression in these measurements; `artifacts/watercolor-impl/tier-candidate-timing.part.md`; `artifacts/watercolor-impl/hitch-measure.md`; `artifacts/watercolor-impl/shared-qual.md` |
| Wet Watercolor (21) | Very complex | 512 px | 2026-11-29, `8d35eb815` → `7aab8c416`, 24 MP Fit: 1.40 → 51.44 updates/s (50.92–51.56); input 1.40 → 51.44/s; completion-gap p99 925.7 → 43.1 ms; post-lift observed buffer cadence 1.75 → 56.6/s, p99 803.7 → 313.0 ms; 2026-11-30, `b7ce9be8b` → `60dc71886`: post-lift first 6 s buffer cadence 60.3 → 65.9/s, p99 55.8 → 44.6 ms; 2026-11-30, `0894ce10f` → `ca4f0b320`: 50.83 → 50.86 updates/s (50.65–52.25 → 50.52–51.43), input 50.83 → 50.86/s, completion-gap p99 46.19 → 48.94 ms; post-lift observed buffer cadence 55.06 → 54.20/s, p99 323.72 → 301.41 ms | Contact and post-lift **not met**; shared miss with main; no regression in these measurements; `artifacts/watercolor-impl/tier-candidate-timing.part.md`; `artifacts/watercolor-impl/hitch-measure.md`; `artifacts/watercolor-impl/shared-qual.md` |
| Loaded Oil (22) | Very complex | 512 px | 1.8 updates/s (1.8–1.8); input 2.0/s; completion-gap p99 1050.0 ms | **Not met** |
| Palette Knife (23) | Very complex | 512 px | 1.6 updates/s (1.6–1.6); input 1.7/s; completion-gap p99 1262.1 ms | **Not met** |
| Wet Round (11) | Very complex | 512 px | 2.6 updates/s (2.5–2.6); input 2.7/s; completion-gap p99 466.7 ms | **Not met** |
| Natural Blender (24) | Very complex | 512 px | 1.9 updates/s (1.9–2.0); input 1.9/s; completion-gap p99 618.8 ms | **Not met** |
| Smudge (10) | Very complex | 512 px | 8.5 updates/s (8.3–8.7); input 8.5/s; completion-gap p99 139.3 ms | **Not met** |
| Soft Blender (45) | Very complex | 512 px | 7.6 updates/s (7.5–8.2); input 7.6/s; completion-gap p99 167.2 ms | **Not met** |
| Blur (46) | Very complex | 512 px | 10.3 updates/s (10.3–10.4); input 10.3/s; completion-gap p99 120.6 ms | **Not met** |
| Sharpen (60) | Very complex | 512 px | 31.5 updates/s (31.2–31.6); input 31.6/s; completion-gap p99 45.2 ms | **Not met** |
| Blending Knife (56) | Very complex | 512 px | 1.2 updates/s (1.1–1.2); input 1.2/s; completion-gap p99 1461.9 ms | **Not met** |
| Blending Stump (65) | Very complex | 512 px | 8.9 updates/s (8.9–9.0); input 8.9/s; completion-gap p99 143.5 ms | **Not met** |
| Tissue (66) | Very complex | 512 px | 7.3 updates/s (7.2–7.3); input 7.3/s; completion-gap p99 171.9 ms | **Not met** |
| Chamois (143) | Very complex | 512 px | 14.7 fresh updates/s; gap p99 127.8 ms, same run as the Kneaded Eraser (Tissue in the same run: 17.1, gap p99 111.2 ms). At its default 260 px: 50.0; gap p99 34.1 ms | **Not met** |
| Grainy Blender (48) | Very complex | 512 px | 5.6 updates/s (5.5–5.8); input 5.6/s; completion-gap p99 222.5 ms | **Not met** |
| Texture-Keeping Blender (61) | Very complex | 512 px | 2.6 updates/s (2.5–2.6); input 2.8/s; completion-gap p99 596.4 ms | **Not met** |
| Hue Blender (62) | Very complex | 512 px | 9.5 updates/s (9.3–10.2); input 9.7/s; completion-gap p99 129.8 ms | **Not met** |
| Wet Blender (57) | Very complex | 512 px | 3.1 updates/s (3.1–3.1); input 3.3/s; completion-gap p99 379.0 ms | **Not met** |
| Color Mixer (58) | Very complex | 512 px | 2.9 updates/s (2.9–2.9); input 3.1/s; completion-gap p99 396.4 ms | **Not met** |
| Mixing Brush (59) | Very complex | 512 px | 2.4 updates/s (2.4–2.5); input 2.6/s; completion-gap p99 459.5 ms | **Not met** |
| Bristle Blender (47) | Very complex | 512 px | 12.1 updates/s (11.8–12.4); input 12.1/s; completion-gap p99 106.7 ms | **Not met** |
| Painterly Blender (50) | Very complex | 512 px | 1.7 updates/s (1.6–1.7); input 1.9/s; completion-gap p99 854.7 ms | **Not met** |
| Crystal Blender (51) | Very complex | 512 px | 8.4 updates/s (8.3–8.5); input 8.6/s; completion-gap p99 146.9 ms | **Not met** |
| Marbling (52) | Very complex | 512 px | 3.3 updates/s (3.2–3.4); input 3.5/s; completion-gap p99 405.4 ms | **Not met** |
| Comb Blender (53) | Very complex | 512 px | 13.8 updates/s (13.5–14.2); input 14.0/s; completion-gap p99 91.8 ms | **Not met** |
| Scatter Blender (49) | Very complex | 512 px | 25.5 updates/s (25.3–25.7); input 25.7/s; completion-gap p99 54.7 ms | **Not met** |
| Dither Blender (55) | Very complex | 512 px | 81.33 updates/s (79.98–82.14); fresh input 81.33/s; worst completion-gap p99 30.76 ms | **Not met**; [brush contact comparison](#dither-pickup-within-the-brush) |
| Liquify Push (12) | Very complex | 512 px | 45.89 fresh updates/s (45.47–46.07); fresh completion-gap p99 ≤44.84 ms | **Not met** |
| Liquify Twirl Clockwise (36) | Very complex | 512 px | 31.52 fresh updates/s (31.34–31.96); fresh completion-gap p99 ≤83.66 ms | **Not met** |
| Liquify Twirl Counterclockwise (13) | Very complex | 512 px | 31.12 fresh updates/s (30.55–31.15); fresh completion-gap p99 ≤87.86 ms | **Not met** |
| Liquify Pinch (37) | Very complex | 512 px | 53.85 fresh updates/s (45.30–54.14); fresh completion-gap p99 ≤67.69 ms | **Not met** |
| Liquify Expand (38) | Very complex | 512 px | 55.95 fresh updates/s (55.69–56.71); fresh completion-gap p99 ≤47.49 ms | **Not met** |
| Liquify Crystals (39) | Very complex | 512 px | 33.94 fresh updates/s (33.92–34.10); fresh completion-gap p99 ≤56.98 ms | **Not met** |
| Liquify Edge (63) | Very complex | 512 px | 45.08 fresh updates/s (43.46–46.76); fresh completion-gap p99 ≤71.68 ms | **Not met** |
| Liquify Reconstruct (64) | Very complex | 512 px | 55.70 fresh updates/s (53.27–56.83); fresh completion-gap p99 ≤57.81 ms | **Not met** |
| Clone Stamp (40) | Very complex | 512 px | 115.7 fresh updates/s; completion gap p99 15.2 ms | **Met for drawing** |
| Healing Brush (41) | Very complex | 512 px | 113.7 fresh updates/s; completion gap p99 15.2 ms | **Met for drawing** |
| Spot Healing Brush (42) | Very complex | 512 px | 119.7 fresh updates/s; completion gap p99 13.6 ms | **Met for drawing** |

During contact the MovinkPad 11's renderer took 18.8 ms of GPU timestamp elapsed
time per sampled frame against the 11.1 ms budget; hardware busy time was
unavailable, and the post-lift cause is open
(`artifacts/watercolor-impl/official-scene-attribution.md`).

Retouching rows use the integrated-compositor measurements below, copying from the photo marked as a reference layer.

### Dither pickup within the brush

Measured on 2026-10-22 on the reference Wacom MovinkPad 11, Mali-G57 MC2,
thermal status 0, using optimized release benchmark APKs. The baseline is
`bc25c671c`, which preserves source colors but permits pickup outside the tip.
The new implementation accumulates each donor's actual contact exposure and
caches its immutable palette order. Dither is 512 px at pressure 1, Fit zoom
0.2964375, default workspace and panel glass, Stats off and 16 ms prediction.
The 310 × 150 screen-pixel ellipse differs from the older blender profile above.
Each workload has three warmed 10 s strokes; the empty layer has three 5 s
strokes. Fresh-input and completed-update rates agree. Gaps below are the worst
p99 across the three strokes.

| Paint being blended, 6000 × 4000 canvas | Baseline → brush contact, completed updates/s | Completion-gap p99, baseline → brush contact |
| --- | --- | --- |
| Tier photo itself | 13.59 / 14.18 → 21.17 | 114.66 / 99.73 → 78.26 ms |
| Empty paint above the tier photo | 30.55 → 81.33 | 53.53 → 30.76 ms |
| Black 512 px G-Pen stroke against transparency | 27.96 → 63.42 | 52.96 → 30.64 ms |
| Three solid G-Pen color bands and a thin fourth-color mark | 29.96 → 63.14 | 49.50 → 30.41 ms |

Photo uses a baseline/candidate/baseline bracket: baseline stroke rates range
13.57–13.68 and 13.48–14.33 updates/s; candidate rates range 21.08–21.18.
The candidate median improves by 52% against the mean of the two baseline
medians. The other fixtures improve by 111–166%. The authored fixtures contain
one Ink layer and hidden Paper; Photo uses the normal two-layer document.
All four workloads still miss the 90 updates/s and 22.2 ms p99 targets.
These are completed canvas updates, not scanout or physical pen latency.

The first contact on the empty layer has a next-GPU-completion diagnostic of
143.64–146.47 ms before and 139.89–149.43 ms after. A fresh-process diagnostic
of three 500 ms contacts separated by 2.5 s gives a median next-GPU completion
of 27.81 / 36.05 ms in the baseline brackets and 32.57 ms in the candidate;
the candidate median lies within observed baseline drift. Individual candidate
contacts range 24.95–40.86 ms. These diagnostics do not measure physical pen
latency.

Each touched 256² page needs 4 MiB for its two exposure/palette surfaces,
or 6 MiB with explicit post-stroke edges; this scratch retires after correction
and replay end. Mali-G57 offline compilation reports zero register spills,
zero stack use and zero local allocation.

A matched 30 s Photo stroke and 10 s idle capture changes peak tracked GPU
allocation from 1470.66 to 1686.96 MiB (+216.30 MiB), reserved GPU memory from
1494.40 to 1702.40 MiB and process PSS from 1965.83 to 2160.53 MiB. After idle,
allocated GPU memory is 1167.49 → 1166.96 MiB and PSS is 1670.94 → 1612.01 MiB;
the added state retires. Minimum system memory available is
3210.62 → 3226.48 MiB during these captures.

Baseline APK SHA-256: `e03abb7d3a5292ed901598fd6e8baa5f20f766a396999986560f6bb3bba723a7`;
brush-contact APK: `83846a2127c589d05ed5a09cbb740b3ad9cb236ce0a4abb7abd9ab61b889cc32`.
Raw runs, source identities, fixture recipes, memory and restart diagnostics:
`artifacts/dither-footprint.local/android/`.

The matched desktop diagnostic uses the RTX PRO 6000 Blackwell Max-Q, Vulkan,
driver 615.71.09, a 4096² canvas and 32 visible layers. Both binaries warm and
undo the complete scenario before measurement. Interleaved ABBA sets, each with
three repetitions, change moving-frame CPU p50/p95/p99 from
0.628/1.402/2.237 ms to 0.652/1.243/1.884 ms and completed-frame spans from
0.837/2.051/2.731 ms to 0.851/1.667/2.444 ms. Maximum moving completion is
3.272 → 3.075 ms; pen-up p99 is 7.166 → 7.964 ms. Neither version has a measured
frame over 8.33 ms in these continuous-motion runs. A separate matched diagnostic
with 2.1 s idle changes nine first-motion completions from 1.983–3.591 to
2.186–3.639 ms and moving p99 from 5.766 to 5.109 ms. Idle pen-up p99 grows
from 15.138 to 17.575 ms; six baseline and seven candidate pen-ups exceed
8.33 ms. Resident canvas memory grows from 758.4 to 1123.4 MiB; capture backing
peaks at 89.3 → 94.5 MiB. Work counters and rendered images match
exactly. These serialized offscreen spans do not qualify desktop presentation or
any tablet tier. Raw frames: `artifacts/dither-footprint.local/local/selector-final-*`.

### Retained-map Liquify

Measured on 2026-10-20 on the Wacom MovinkPad 11, Mali-G57 MC2, with the
retained-map implementation based on `b7fb3654a`. Benchmark APK SHA-256:
`7a5a27c61b93890c744413a0f31a4d6c54c074377884af3ac8e7c3bb2f115c05`.
The eight rows above use the 6000 × 4000 photo, Size 512, full pressure,
16 ms prediction and three five-second contacts after shader warm-up.
`--paint-layer-name Photo` selects the photo itself. Reconstruct first seeds
its map with a five-second Push stroke; each measured contact is undone before
the next.

The 300 × 180 screen-pixel semiaxes run at Fit zoom 0.296438 in the
2200 × 1440 viewport. Sketch is collapsed and Stats is closed; thermal status
is zero. Adaptive refresh is enabled for the benchmark application. A display
dump before the matrix verifies the active 90 Hz mode; all 24 trials record
the host's nominal 11.111111 ms interval, not physical display timing. Hardware
refresh was not captured per trial. Values are median completed
updates consuming fresh input per second with the three-run range, and the
worst run's fresh completion-gap p99. Completed nonempty and fresh-input rates
are equal except for two additional completed updates in one Expand trial.
They do not measure physical scanout or pen-to-display latency. Every mode
misses both 90/s and the 22.2 ms gap limit. Ordinary-stroke
pen-up settlement reaches 846 ms for Push, including momentum and publication.

## Layer attachment comparison

Measured on 2026-10-04 on the Wacom MovinkPad 11. Current M1 source is
`bc295637a65387dc8a712d3841fb553ec85057fa`; the matched control is
`10811a2ee47165cdfeb05f9f0cc23df2b73263d6` with identical test-only brush
instrumentation. Both use release Rust in the unminified Android benchmark APK.
Frozen sources, harness hashes, APKs and raw records are under
`artifacts/layer-attachment-{control,m1}-rebased/`;
`matched-final-comparison.json` records the paired geometry and results.

The same 6000 × 4000 Sony photo has one empty paint layer above it, Perceptual
blending, Navigator open, Stats and tracing closed, default glass and 16 ms
prediction. Thermal status is zero before and after every fixture. Each fixture
has a priming stroke undone and three warmed five-second runs. Fit is 15.99%;
the 210 × 110 surface-pixel ellipse keeps the entire 1536 px footprint inside
the photo. Camera and geometry match exactly. The owner-blur fixture attaches
Gaussian Blur at sigma 8 to the photo and clips the paint above it; metadata
validates the attachment, row order and actual radius.

| Workload | Control fresh updates/s, median (range) | Current fresh updates/s, median (range) | Current timing | Qualification |
| --- | ---: | ---: | --- | --- |
| Continuous G-Pen 1536 px | 62.17 (61.54–62.23) | 62.03 (61.74–62.13) | Fresh completion-gap p99 22.91–23.55 ms | Paired ranges overlap; 90/s and 22.2 ms criteria not met |
| Continuous G-Pen 32 px | 197.97 (197.24–198.12) | 197.84 (197.47–197.94) | Fresh completion-gap p99 8.05–8.50 ms | Measured stroke criteria met; fresh ranges overlap |
| Clipped 1536 px, repeated contacts | Active 19.23 (18.01–20.41) | Active 20.01 (19.21–20.80) | Renewed-completion p99 63.84–71.26 ms; pending input-queue p99 3.72–4.25 ms | Refinement diagnostic; paired rates and renewed completion overlap |
| Paint clipped to an attached Gaussian, repeated contacts | No equivalent owner fixture | Active 20.80 (20.80–21.22) | Renewed-completion p99 82.54–92.65 ms; pending input-queue p99 3.57–4.36 ms | Refinement diagnostic; no prior owner equivalent claimed |

Repeated-contact rows use 100 ms contacts and 100 ms pauses. Their denominator
is the summed active contact windows, approximately 2.5 seconds, excluding idle
pauses. They do not qualify sustained 90/s motion. Clipping observes 24 resumed
contacts while refinement is pending per run; owner blur observes 25. Renewed
completion means are 54.18–57.01 ms for clipping, versus 56.28–57.61 ms on the
control, and 55.67–57.69 ms for owner blur. The owner-blur tail remains higher.
Clipped settling is 864–907 ms, versus control 827–924 ms; owner-blur settling
is 5.49–6.34 seconds. New contacts interrupt that work. These timing counters
do not establish unchanged-effect reuse or GPU execution time.

At 32 px, total completed updates including prediction are 308.18–312.75/s
(median 312.31), versus control 314.59–317.95/s (median 315.04). The reverse-order
control reaches 313.11–316.72/s (median 315.98), retaining a 1.16% median
difference. Fresh-input ranges overlap both control batches, but the smaller
prediction-inclusive rate remains recorded; it is not fresh-input throughput.

Rates count completed raster work, not display scanout or physical pen latency.
The panel holds 60 Hz, so no 90 Hz presentation or complete simple-brush-class
qualification is claimed. Current Gaussian-slider, low-tier and top-tier
attachment measurements remain unverified. Earlier Gaussian measurements and
rejected intermediate binaries remain in their own artifacts and do not qualify
this final source.

## G-Pen at the 1536 px guarantee

Measured on 2026-10-01 UTC on the Wacom MovinkPad 11 at `2e7dd29f4`:
6000 × 4000 reference photo beneath one empty paint layer, Perceptual blending,
Fit, 310 × 150 px ellipse, 200 Hz injected stylus samples and 16 ms prediction.
The optimized release benchmark uses the default workspace with Navigator and
Stats closed. Each size has a priming stroke undone followed by three warmed
five-second strokes. Tracing and memory sampling are disabled; all before/after
thermal-status readings are zero. Both sizes use the same APK and setup.
The observed zoom is 15.99%. The path leaves at least 5.96 surface pixels
between the full 2048 px brush footprint and the photo edge; the 1536 px
footprint leaves at least 46.90 pixels.

| G-Pen diameter | Fresh completed updates/s, median (range) | Completion-gap p99, range | Settling after pen-up, median | Qualification |
| --- | ---: | ---: | ---: | --- |
| 1536 px, guaranteed size | 55.64 (54.86–56.06) | 31.87–33.45 ms | 540 ms | Below 90/s; gap exceeds 22.2 ms |
| 2048 px, above guarantee | 33.36 (33.11–33.47) | 45.61–56.32 ms | 708 ms | Above-guarantee comparison |

Reducing diameter raises this stroke's fresh throughput by 66.8%. The 1536 px
row still needs 61.7% more throughput to reach 90/s, along with shorter tail
gaps. This size comparison is not a renderer-code speedup or a hardware
impossibility proof. It does not qualify other trajectories, the rest of the
simple-brush class or 90 Hz screen presentation. The previously measured
2048 px refinement and contact latencies below retain their original conditions.

The wider 479.7 × 299 px path clips the brush at the photo edges. The same APK
reaches 71.59 fresh updates/s at 1536 px and 48.03/s at 2048 px on that path,
with completion-gap p99 24.94–28.21 and 35.65–37.79 ms. Those are diagnostic
comparisons and do not qualify the contained-footprint workload required by
[the measuring guide](measuring.md#rules). The older wide-path 2048 px records
below also retain that distinction.

Optimized benchmark APK SHA-256:
`eb91ff69cafd3560603e242fda1e46af9f372d97b4004442ed95927cc1ffd2cc`.
Raw records, immutable APK and build provenance:
`artifacts/mid-tier-1536/contained-gpen-{1536,2048}`, `contained-results.json`
and `provenance.json`. The clipped diagnostics remain in `gpen-{1536,2048}`.

## G-Pen above the 1536 px guarantee

Measured on 2026-09-30 against `ba8835fec`: the tier photo beneath one paint
layer, Perceptual blending, 2048 px G-Pen, Fit, 16 ms prediction, default
workspace with Stats closed, warm-up and three five-second strokes. Thermal
status is zero. This historical front-stack and covered-pixel candidate raises fresh input
throughput from 37.72 to 49.02 updates/s. Completion-gap p99 is
32.55–34.35 ms. The 90/s rate target and 22.2 ms gap target remain open.
This does not qualify the class or its other brushes.
Settling increases from 671–679 ms to 787–811 ms; smaller idle-refinement
batches trade completion time for admission of fresh input.

Candidate: `c452a0642` (production source matches `fc5d00fd5` after the
test-fixture rebase), optimized benchmark APK SHA-256
`865b0dd05b8253b3b22eac806136023a5befeac5b642e5fddb2f3cd24194d047`.
Raw records: `artifacts/optimization-roi/{current-main,final}-mid-fit`.

### Layer-neutral composition and refinement

Measured on 2026-09-30 on the MovinkPad 11: 24 MP Perceptual photo, G-Pen
2048 px at Fit, 479.7 × 299 px path, 16 ms prediction, default workspace,
Stats closed and thermal status zero. Three warmed five-second strokes in the
selected balanced-root, four-page build reach 48.04 fresh updates/s
(47.90–48.08), with completion-gap p99 36.78–38.06 ms. The 90/s and 22.2 ms
targets remain open.

The controlled two-page build reaches 47.96/s. Restoring four-page batches
shortens median settling from 903 to 687 ms, while median resumed-contact
GPU completion changes from 89.1 to 92.4 ms. Allowing fresh-input submission
behind one unfinished batch reduces median submission from 48.5 to 27.8 ms
and GPU completion from 112.6 to 92.4 ms against the four-page gated control.
Continuous-stroke rates are unchanged. The cap is restored to four; queueing
remains. See [responsiveness](responsiveness.md#refinement-batch-tradeoff) for
the complete controls and limits.

Source base: `1557688aa` plus the layer-neutral root and four-page cap changes.
Optimized release benchmark APK SHA-256:
`05d747e5f3e6417e9ea3a96a0d1b5bfe38a3aca00744891bbdd01c9a37334a8b`.
Raw records: `artifacts/refinement-tradeoff/four-overlap-mid-constant`;
the source patches and other controls are in the same artifact directory.

## Retouching with the integrated compositor

Measured on 2026-09-29 on the reference tablet: 24 MP Perceptual photo,
512 px brushes, Fit zoom, 479.7 × 240 px trajectory, 16 ms prediction, three
five-second strokes per brush. Stats is closed. Fresh
updates count completed frames that consumed new real pen samples.

| Brush | Fresh updates/s, median | Completion gap p99, median | Moving-stroke rate |
| --- | ---: | ---: | --- |
| Clone Stamp | 115.7 | 15.2 ms | Meets 90/s |
| Healing Brush | 113.7 | 15.2 ms | Meets 90/s |
| Spot Healing Brush | 119.7 | 13.6 ms | Meets 90/s |

These measurements cover drawing. Clone settles in 470–566 ms; Healing in
1633–1830 ms and Spot Healing in 2702–2821 ms. Completion after pen-up remains an
open gate. They do not qualify presentation-paced navigation or the other
brushes. The measured build integrates `64036b643` with `13720d303`, bounded
bakes, the healing solver optimization and sparse stroke replay. Its APK SHA-256
is `be9a9ad367b9a0215ea5f57ac9d14028818d1f029fe8787324b66d3d4ac71e48`.
Raw reports are in `artifacts/integration/source-record-batch/mid`.

## Transform presentation

Measured 2026-09-29 on the 24 MP Perceptual reference photo at Fit, release Rust,
default glass and Stats closed. Each row contains three warmed five-second
gestures, with thermal status zero. Values are medians across runs. The harness
sets Navigator visibility explicitly and asserts the renderer's overview count.

| Journey | Navigator closed, completed updates/s | Navigator open, completed updates/s |
| --- | ---: | ---: |
| Placed-photo translation | 99.42 | 82.08 |
| Placed-photo resize, bar hidden | 90.87 | 79.23 |
| Placed-photo resize, bar visible | 90.64 | 78.90 |
| Pixel transform translation | 186.54 | 79.90 |
| Pixel transform resize: Free | 182.14 | 77.72 |
| Pixel transform: Distort | 168.17 | 73.10 |
| Pixel transform: Warp | 72.48 | 69.36 |

Median screen rates are 58.88–59.19 presents/s with Navigator closed and
58.87–59.20 with it open; median screen interval p99 is 16.78–16.81 ms.
These rates do not qualify the 90 Hz tier: the panel presents at 60 Hz.
SurfaceFlinger screen timestamps do not independently establish canvas scanout.

Single-input affine and perspective previews sample their retained source
directly into presentation when Navigator is closed. In these measured builds, a
visible Navigator shares a materialized composition with the main canvas to
preserve area-filtered preview quality. Opening its panel also changes the Fit camera and work area;
open/closed rates are different workloads, not an isolated panel-cost estimate.

Closed-panel build: `e41ee80fe` plus direct transform presentation, Navigator
materialization and placement refinement scheduling, benchmark APK SHA-256
`ede35aa5b23bd8770d1207929e1b633a25b481f7987eb7201645125a11e013e3`.
Raw runs: `artifacts/latency-investigation/deferred-9-mid-closed-fixed`.
Open-Navigator rows also include fragment materialization and source-specific
main-view shader entries, APK SHA-256
`1dbac0ef1dcf9208709ba3e7df71f0a028e99d6d25e4c60356e7413a270f1208`.
Those runs are in `present-18-mid-navigator`, including its `extra` directory.
Earlier default-panel runs retained Navigator;
they are not evidence for the closed-panel workload.

## Input during Healing finalization

MovinkPad 11 navigation during large Healing/Spot Healing finalization has
input-queue p95 of 15.2–18.4 ms and a maximum of 28.8 ms. The largest settle
callback is 51.7 ms. The one-second pinch probes present at 56.5–58.6/s on the
60 Hz panel; the 90 Hz tier target remains unqualified. System available memory
stays above 1,358 MiB.

Measured on 2026-09-29, three runs per brush on the tier photo, 512 px,
Perceptual, Fit and Stats closed. Dependent painting queues until the healed
raster publishes. The [responsiveness record](responsiveness.md#healing-finalization)
contains the build, workload, tool-action limits and raw records.

## Pinned localization comparison

Measured on 2026-10-01 PDT / 2026-10-02 UTC on the Wacom reference tablet,
comparing `271918681` with source tree `e56742a5`. The release APK hashes and
attribution limits are in the [low-tier comparison](low-tier.md#pinned-localization-comparison).
These observations do not qualify the later GPU-bounds successor.

The 6000 × 4000 Sony photo has one empty paint layer, Perceptual blending,
Fit zoom 15.99%, default Navigator and glass, Stats closed and 16 ms prediction.
Three warmed ten-second OS stylus strokes use G-Pen 1536 px and a contained
310 × 150 px trajectory. Settings, camera and visible layers match; painting
thermal status is zero before and after each run.

| Source sequence | Fresh completed updates/s | Maximum fresh gap p99 | 90 fps / 22.2 ms criteria |
| --- | --- | --- | --- |
| Baseline | 55.54–55.90 | 30.61 ms | Not met |
| Candidate | 55.81–56.45 | 29.55 ms | Not met |
| Repeated baseline | 55.49–56.17 | 28.86 ms | Not met |

The ranges overlap; no regression is demonstrated for this stroke. Both
versions miss the target. This does not qualify other brushes or scanout.

| Numeric motion, three warmed ten-second drags | Baseline UI Hz / maximum p99 | Candidate UI Hz / maximum p99 | Raw canvas completions/s, baseline → candidate |
| --- | --- | --- | --- |
| Exposure | 59.20–59.50 / 16.77 ms | 59.20–59.40 / 16.77 ms | 32.05–32.95 → 31.08–32.42 |
| Chain Exposure | 59.00–59.30 / 33.50 ms | 59.20–59.30 / 16.79 ms | 24.46–24.77 → 24.05–24.67 |

The display holds 60 Hz and neither numeric row meets 90 fps. UI frames and
raw completions do not establish fresh photo previews: completion records
include Navigator and lack effect input/revision pairing. The low-tier numeric
decrease and its attribution limits remain explicit. Numeric thermal status
was zero before every gesture; the final after-snapshot was not captured.

## Brightness to Opacity and Threshold

Measured on the reference tablet on 2026-10-05. Fresh merged first-pair
measurements use `merged-pair` benchmark APK
`5cc546ae3f9bb1a0372f660660757c970949becfca8f90440f3c85edeb75cf97`, built from
`09e2193f86f155977022fadd4248c768b7fd5acc`. Each completed case verifies its
installed APK; raw completion and contact timing are independently recomputed.
Recorded thermal boundaries are zero.

The optimized Android benchmark uses 6000 × 4000, G-Pen 1536 px, default
workspace with Navigator, Stats closed, prediction enabled and workspace ink
color. Motion cases use three warmed five-second strokes. Threshold uses Black,
Threshold Transparency and retained Alpha Threshold 37%; Brightness to Opacity
has no parameters. Enabled and disabled cases use matching authored graphs and
workloads.

**Incremental efficiency accepted; absolute tier targets are not met.** The
revised criterion accepts efficient incremental work over an already failing
disabled baseline. Disabled-baseline failures remain failures; paired throughput
does not isolate GPU filter cost or prove optimality.

| Filter | Blending | Zoom | 64 px canvas on / off | Large canvas on / off | 64 px fresh on / off | Large fresh on / off | Added large canvas time (ms) |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Brightness to Opacity | Perceptual | Fit | 281.35 / 293.35 | 90.19 / 65.10 | 198.23 / 197.36 | 90.19 / 65.10 | -4.273 |
| Brightness to Opacity | Perceptual | 100% | 285.45 / 307.11 | 18.76 / 22.75 | 198.28 / 197.97 | 18.76 / 22.75 | +9.351 |
| Brightness to Opacity | Linear | Fit | 286.73 / 301.95 | 91.14 / 66.86 | 198.05 / 197.35 | 91.14 / 66.66 | -3.984 |
| Brightness to Opacity | Linear | 100% | 284.45 / 308.81 | 19.35 / 23.97 | 197.94 / 197.82 | 19.35 / 23.97 | +9.945 |
| Threshold | Perceptual | Fit | 280.18 / 294.32 | 90.88 / 64.20 | 198.50 / 197.59 | 90.88 / 64.20 | -4.572 |
| Threshold | Perceptual | 100% | 282.58 / 307.64 | 18.94 / 22.93 | 198.30 / 197.88 | 18.94 / 22.93 | +9.178 |
| Threshold | Linear | Fit | 285.60 / 303.67 | 92.67 / 67.02 | 197.91 / 197.32 | 92.67 / 67.02 | -4.129 |
| Threshold | Linear | 100% | 288.09 / 306.27 | 19.54 / 24.14 | 198.23 / 197.98 | 19.54 / 24.14 | +9.746 |

The target is 90 completed canvas updates/s with p99 gaps at most 22.222 ms.
Fresh input-consuming updates and their gaps are reported separately. Medians
above summarize three runs; the gap and age columns show ranges across the three
per-run percentiles. Added time is `1000/enabled rate − 1000/disabled rate`, a
throughput comparison rather than isolated GPU filter timing.

Response measurements for the large brush (ranges across per-run percentiles):

| Filter / blending / zoom / state | Canvas gap p99 (ms) | Fresh gap p99 (ms) | Input age p95 (ms) | Input→GPU p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Threshold / perceptual / Fit / Enabled | 19.93–21.38 | 19.93–21.38 | 40.00–41.00 | 42.37–43.67 |
| Threshold / perceptual / Fit / Disabled | 22.33–22.57 | 22.33–22.57 | 50.00–50.00 | 50.68–53.11 |
| Brightness to Opacity / perceptual / Fit / Enabled | 19.85–21.43 | 19.85–21.43 | 40.00–40.00 | 43.01–44.05 |
| Brightness to Opacity / perceptual / Fit / Disabled | 21.77–23.39 | 21.77–23.39 | 50.00–50.00 | 50.55–51.15 |
| Threshold / perceptual / 100% / Enabled | 58.43–62.94 | 58.43–62.94 | 155.00–155.00 | 157.46–158.74 |
| Threshold / perceptual / 100% / Disabled | 47.88–49.14 | 47.88–49.14 | 130.00–130.00 | 129.19–130.39 |
| Brightness to Opacity / perceptual / 100% / Enabled | 59.86–61.39 | 59.86–61.39 | 155.00–155.00 | 158.28–159.16 |
| Brightness to Opacity / perceptual / 100% / Disabled | 49.02–56.73 | 49.02–56.73 | 130.00–130.00 | 131.13–133.24 |
| Threshold / linear / Fit / Enabled | 19.73–20.21 | 19.73–20.21 | 40.00–40.00 | 40.56–42.28 |
| Threshold / linear / 100% / Enabled | 57.94–59.42 | 57.94–59.42 | 150.00–150.00 | 151.60–153.64 |
| Threshold / linear / Fit / Disabled | 20.66–22.79 | 20.66–22.79 | 45.00–50.00 | 48.39–53.13 |
| Threshold / linear / 100% / Disabled | 45.67–46.92 | 45.67–46.92 | 120.00–120.00 | 123.40–124.03 |
| Brightness to Opacity / linear / Fit / Enabled | 19.93–20.25 | 19.93–20.25 | 40.00–40.00 | 41.91–42.22 |
| Brightness to Opacity / linear / 100% / Enabled | 58.49–59.27 | 58.49–59.27 | 150.00–150.00 | 154.12–154.75 |
| Brightness to Opacity / linear / Fit / Disabled | 21.04–23.84 | 20.47–23.84 | 45.00–50.00 | 48.66–52.84 |
| Brightness to Opacity / linear / 100% / Disabled | 46.32–52.30 | 46.32–52.30 | 120.00–125.00 | 123.06–125.34 |

Among 36 completed motion cases, 18 pass all three runs of the canvas
rate-and-gap gate, 18 pass the fresh rate-and-gap gate, and 16 meet the age
limit. These separate counts do not establish a combined pass.

[Full current rows, individual
gates](../../artifacts/illustration-filters/pair1/merged-pair-performance-doc-draft-mid.txt).
Absolute disabled-baseline misses remain failures; the revised criterion
assesses efficient incremental cost separately.

 | Fit Perceptual large brush | State | Long-stroke settle range (ms) | | --- |
--- | ---: | | threshold | Enabled | 371.31–472.61 | | threshold | Disabled |
458.08–515.41 | | brightness_to_opacity | Enabled | 361.98–368.73 | |
brightness_to_opacity | Disabled | 449.90–503.83 |

Three long strokes give a range, not a settling percentile. Short local-stroke
settling remains separate.

| Three-photo translucent stack, varying pressure | Canvas on / off | Fresh on / off |
| --- | ---: | ---: |
| threshold | 143.85 / 144.90 | 136.19 / 128.87 |
| brightness_to_opacity | 144.03 / 143.29 | 135.74 / 128.79 |

Native pointwise output is evaluated into retained filter images before
reduction. Invalid required native pages are captured in contiguous row batches
of at most 16, skipping valid pages and gaps. Historical native-direct
diagnostic traces and reviews describe this implementation; their older APK
measurements do not qualify this merged build. Current paired rates preserve the
material native-resolution increments: approximately 9–10 ms per effective
canvas update on Mid, 2.5–3.0 ms for Threshold and 4.9–5.4 ms for Brightness to
Opacity on Top. The pointwise algorithm evaluates required changed native pixels
once before reduction. Current 73 GPU tests and 16 refinement tests cover no-op
reuse, bounded passes, native ordering, source leases and the older-path
counterfactual. Source and output bindings cache actual view tuples for the
current and previous frame; different resources require distinct groups. These
code and physical-work checks support scoped algorithmic efficiency acceptance
without proving every measured tail unavoidable or global optimality.

On the 6000 × 4000 canvas, matched Threshold enabled/disabled runs each
completed 20 five-second 1536 px GPen contacts with Undo between contacts, then
retained the final stroke for 120 seconds. Threshold uses Colors=1,
Transparency=1 and alpha threshold=37 in Perceptual blending. Thermal status was
0 at both boundaries of every run. Settling uses nearest-rank p95 across 20
contacts.

| Threshold | Five-second settle p95 (ms) | Max sampled GPU allocated / reserved (MiB) | Max sampled PSS / RSS (MiB) | Minimum sampled system MemAvailable (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Enabled | 485.344 | 1425.77 / 1451.20 | 2123.18 / 2219.66 | 2391.81 |
| Disabled | 521.043 | 1422.86 / 1443.20 | 2149.73 / 2247.32 | 2319.88 |

The maxima and minimum span the whole captured sampler, including setup and Undo
after idle where recorded; maxima are separate samples, not simultaneous or
continuous peaks. Idle comparisons exclude Undo after idle. These long-stroke
settling results do not establish the short local-stroke settling target.

Enabled contact 5→20 endpoints: PSS -62.38 MiB, RSS -26.79 MiB, mappings -463;
tracked GPU allocated +0.05 MiB and reserved +0.00 MiB. During 120.051s idle:
PSS +0.91 MiB, RSS +0.02 MiB, mappings -120, tracked GPU allocated -0.06 MiB and
reserved +0.00 MiB. Disabled contact 5→20 endpoints: PSS -13.61 MiB, RSS +20.48
MiB, mappings -36; tracked GPU allocated +0.06 MiB and reserved +0.00 MiB.
During 120.051s idle: PSS -17.28 MiB, RSS -52.16 MiB, mappings -160, tracked GPU
allocated -0.06 MiB and reserved +0.00 MiB.

After idle, enabled minus disabled was PSS +40.66 MiB, RSS +40.02 MiB, tracked
GPU allocated +2.85 MiB and reserved +8.00 MiB. These are separate
processes/runs with matching requested setup; the differences do not isolate
allocator or driver history.

The private-photo large accepted-affine journey passed in 189.541s: 20 nonzero
drags, accepted Apply, 120.155s idle, resumed nonzero drag and Apply. All 30
snapshots and 21 input probes share one PID and ordered boot times; map counts
and live canvas input paths match. This exercises accepted resource high-water,
not an exceptionally large individual command buffer.

| Large affine stage samples | GPU allocated / reserved (MiB) | PSS / RSS (MiB) | Minimum system MemAvailable (MiB) |
| --- | ---: | ---: | ---: |
| Separate maxima over 30 stages | 1411.47 / 1431.00 | 2287.96 / 2385.83 | 2437.45 |

Accepted idle: PSS -126.55 MiB, RSS -147.60 MiB, mappings -200, tracked GPU
allocated +0.00 MiB and reserved +0.00 MiB. Idle end→resumed Apply: PSS +21.88
MiB, RSS +18.62 MiB, mappings +143, tracked GPU allocated +0.00 MiB and reserved
+0.00 MiB.

[Large-affine resource
ledger](../../artifacts/illustration-filters/pair1/mid-merged-pair-large-memory-summary.json).

PSS is process-level evidence, not isolated driver command-memory accounting.
Snapshot fields are read sequentially; nearest same-PID contact PSS samples are
strictly inside idle with explicit time offsets. Mapping counts do not count
command pools. These sampled runs establish neither a transient peak bound, a
per-command byte bound, nor a leak or its absence.

[Current resource ledger and raw
audit](../../artifacts/illustration-filters/pair1/merged-pair-current-memory-summary.json).

Resumed 100 ms contacts use three runs of 21 contacts per state. Cold is the
first contact; warm groups use actual pending-composition flags. Requested 5
ms/1,000 ms gaps alone do not determine actual state. The table reports actual
warm pending/settled next GPU completion, including completions after release;
GPU completion is not scanout.

| Filter | Requested gap (ms) | Actual warm group | Count on / off | Next GPU p95 on / off (ms) | Added p95 (ms) |
| --- | ---: | --- | ---: | ---: | ---: |
| threshold | 5 | warm_pending | 60 / 60 | 287.76 / 242.92 | +44.839 |
| threshold | 1000 | warm_settled | 60 / 60 | 58.72 / 52.22 | +6.502 |
| brightness_to_opacity | 5 | warm_pending | 60 / 60 | 290.34 / 236.67 | +53.675 |
| brightness_to_opacity | 1000 | warm_settled | 60 / 60 | 59.16 / 51.67 | +7.492 |

All completed matched resume rows fail absolute throughput and input-age
criteria. Contacts without an active-window fresh completion remain failures;
post-release completions count only as latency evidence. Final-input settling is
not per-contact settling p95. Positive paired contact penalties remain material
unresolved observations; historical traces do not establish their current cause
or inevitability. They remain explicit limitations of the scoped algorithmic
efficiency acceptance.

| Contacts without fresh completion in the active window | 5 ms enabled / disabled | 1,000 ms enabled / disabled |
| --- | ---: | ---: |
| threshold | 60/63 / 63/63 | 1/63 / 3/63 |
| brightness_to_opacity | 60/63 / 63/63 | 1/63 / 3/63 |

[Current raw resume
recomputation](../../artifacts/illustration-filters/pair1/merged-pair-matched-resume-summary.json).
Measurements remain attributed to benchmark APK
`5cc546ae3f9bb1a0372f660660757c970949becfca8f90440f3c85edeb75cf97`; final
fixture-correction APK confirmation is separate and does not relabel these
samples.

Separate final APK
`9de4984f656bbbd12a17e3023f7fc85e959d10d9885a3cc6d6150e3d25026c76` confirmation
uses three warmed Fit, Perceptual large-brush strokes per state. The
fixture-only correction has a separate runtime-equivalence audit; the full
matrix and resource evidence above remain attributed to the measured APK.

| Final APK Fit confirmation | Canvas on / off | Fresh on / off |
| --- | ---: | ---: |
| threshold | 91.46 / 64.49 | 91.46 / 64.49 |
| brightness_to_opacity | 91.46 / 64.54 | 91.46 / 64.54 |

[Final APK primary raw
audit](../../artifacts/illustration-filters/pair1/merged-pair-final-matched-evidence-audit-primary.json).
Native paint/mask/history/reopen and parameter/source-persistence checks pass
separately on both tiers. The Top supplemental trace and identical rerun fail
strict GPU coverage and remain preserved.

## Zoom settings navigation comparison

The 2026-10-09 1.0.12 run uses the tier photo, an empty paint layer and the
Navigator, warm shaders, thermal status 0 and three five-second gestures.
SurfaceFlinger actual-present timestamps establish the displayed rates. The
`smooth_zoom` benchmark uses native stylus input and verifies changing zoom
percentages without changing the drawing revision.

Baseline `f02d74518` horizontal Zoom measured 50.77–50.90 fps, p99 50.26–50.33 ms. Both
builds miss this tier. The measured build includes upstream rendering changes
as well as Zoom settings, so this comparison does not isolate their cost or
establish no regression.
Current per-gesture evidence: `artifacts/navigation-controls/zoom-audit-20261009/post-rebase-results.json`.

## Pen pressure response diagnostic

The 2026-10-10 build based on `12779d197` uses the authored soft pressure
response on the MovinkPad 11, with release Rust, an optimized benchmark APK,
the 6000 × 4000 reference photo and an empty paint layer at Fit. A pressure-varying
G-Pen at 1536 px follows a 310 × 150 surface-pixel ellipse. After one primer,
three five-second strokes measured 80.18, 81.40 and 81.27 GPU-completed updates/s.
Fresh-input completion-gap p99 was 24.98, 25.72 and 24.98 ms. These miss the
90/s and 22.2 ms completion criteria; they do not establish a regression against
a matched baseline. Thermal status was zero before and after.

The physical panel was running at 60 Hz and would not change refresh mode.
These are GPU completion measurements, not scanout timestamps. The pressure
utility's 90 Hz presentation target remains unmeasured. Raw reports, APK/JNI
hashes and provenance are in `artifacts/pen-pressure/android-mid-20261010/`.

## Pen response utilities

Measured on 2026-10-24 on the reference MovinkPad 11 at `d44a2bb89`, using
an unminified, non-debuggable Android benchmark APK and Rust release profile.
The 6000 × 4000 reference photo is below one empty paint layer at Fit, with
the default Sketch workspace, Navigator visible, Stats hidden and Low panel
glass. Thermal status is zero before and after. The private test application's
Adaptive entry is enabled after installation; supported rates are 60/90 Hz,
and utility interaction requests and observes 90 Hz during all 18 runs.

The existing canvas-bar harness measures three six-second gestures per case
after priming. Window dragging follows a 200 × 100 logical-pixel ellipse;
curve dragging follows a 12 × 6 surface-pixel sinusoid. These use OS-injected
stylus contacts. Live previews use Activity-dispatched synthetic pen hover
with varying pressure, inclination and direction. Rates and intervals are
Android window `FrameMetrics` during motion, not renderer submissions or
SurfaceFlinger scanout correlations.

| Utility motion | Presented fps, three runs | Worst gap p99 ms | 90 Hz target |
| --- | --- | ---: | --- |
| Pressure window drag | 88.58 / 89.25 / 88.91 | 11.193 | Met |
| Pressure curve drag | 88.91 / 89.25 / 89.25 | 11.187 | Met |
| Pressure live preview | 87.74 / 88.75 / 88.24 | 22.325 | Gap limit missed |
| Tilt window drag | 89.08 / 87.75 / 89.08 | 22.326 | Gap limit missed |
| Tilt curve drag | 88.26 / 88.75 / 88.75 | 11.226 | Met |
| Tilt live preview | 88.58 / 88.58 / 88.40 | 11.321 | Met |

Every run passes the 85.5 fps display-paced floor. The worst gaps for pressure live preview and
tilt-window dragging exceed the nominal 22.2 ms interval limit by about 0.13 ms;
the complete six-case target is not met. Sensor Activity-dispatch CPU p99 is
0.493–0.565 ms for pressure and 0.456–0.550 ms for tilt. This includes capture,
Compose routing and queue enqueue, excluding native-owner execution; it does
not isolate metadata-registration cost.

The earlier frozen APK, `f84a3d871ea8c442005e83d459079a3dbdcc91bc9e808bd768011089a98d9b0d`,
ran at 60 Hz with the private app's Adaptive entry disabled. Dragging measured
59.37–59.71 fps and sensor previews 29.85–30.02 fps by median; the latter used
the old 33 ms moving-model publication limiter. The current host coalesces
sensor publication on the owner's display callback and includes utility motion
in the workspace's refresh request. These builds also differ in upstream native
presentation code, so this is diagnostic history rather than a controlled speed
comparison.

Current APK SHA-256 is
`a3f6036b334fd3497bf5cfe972a6222f19c80e5ebc2ad30ab3c06b0a648a0c2c`;
JNI SHA-256 is
`3f42bce45e7dbcd691367d9fa3b930f65422f9b9ad84571df17207e6174d574c`.
Source/APK hashes, per-run summaries and the earlier baseline are recorded under
`artifacts/pen-tilt-editor/`; raw reports, refresh setup XML and thermal evidence
are retained in `/mnt/localssd/capycanvas1-tilt-editor-android/`. These measurements
apply only to this reference device and these utility motions.

## Animated filters diagnostic

Measured on 2026-10-18 on an XP-Pen Magic Note Pad, whose Mali-G57 MC2 matches
this tier's GPU; it is not the reference tablet. The ignored renderer test
`photo_filter_frame_time`, cross-built with `cargo ndk` in release, renders the
6000 × 4000 reference photo under each filter at Fit in a 1920 × 1200 view and
advances its animation one frame at a time. The control is `9a2dba37f`; the
optimized build adds display-grid evaluation and the noise changes. Values are
the median time to GPU completion of ten animated frames from two ABBA-ordered
runs, with thermal status zero before each run. A full recomposite without a
filter takes 39 ms in both builds. Each run sets `CAPY_FILTER_NAME`,
`CAPY_FILTER_EXTENT=6000x4000`, `CAPY_FILTER_VIEW=1920x1200` and
`CAPY_FILTER_PHOTO_RGBA` (raw RGBA of the photo at that extent), then runs the test
binary with `--ignored --exact tests::filter_library::investigation::photo_filter_frame_time`.

| Filter | Before ms | After ms | Speedup |
| --- | ---: | ---: | ---: |
| Film Grain | 3360 | 43.0 | 78× |
| Ripple | 3326 | 87.6 | 38× |
| Rainy Glass | 3321 | 85.1 | 39× |
| VHS | 3366 | 97.6 | 34× |
| CRT | 3392 | 99.6 | 34× |
| Heat Haze | 3416 | 96.4 | 35× |
| Iridescence | 3388 | 43.9 | 77× |
| Domain Warp | 3762 | 113.1 | 33× |

Before, every animated frame evaluated the filter at document resolution.
The filters now run on the reduced display grid, 3000 × 2000 here; Film Grain
and Iridescence share the fused pointwise pass. The remaining image-filter
cost is mostly that grid's Float32 input and output traffic: the same frame
with a pass-through Ripple takes about 67 ms. The 512-texel window split that
keeps native controls responsive costs about 8 ms of it.

The 9504 × 6336 top-tier photo in the same view fits on the 2376 × 1584 grid:
Ripple 7461 → 58.8 ms (127×) and Domain Warp 8461 → 74.4 ms (114×). When Fit
falls between 25% and 50%, that photo's reduced grid exceeds the display cache
budget and evaluation stays at document resolution; a Samsung Tab S7 at
2560 × 1600 took 5.7–9.0 s per frame in both builds. Raw logs and binary
hashes are in `artifacts/animated-filters-20261018/`.

## Paper lighting diagnostic

Measured on 2026-10-18 on an XP-Pen Magic Note Pad (MNP1095), whose Helio G99
class SoC and Mali-G57 MC2 match this tier's hardware; it is not the reference
tablet, and its panel ran at 90 Hz. `AndroidCanvasBarBenchmarkTest` with
`-e scenarios paper` opens the synthetic tier photo, shows a rough Paper with
Texture visibility raised, and drags each Paper control for 5 s in Properties
with OS injected touch: Texture visibility, a circle around the Light dial, and
Shows through paint between 20% and 80% (the first two at 100% Shows through
paint). The
benchmark APK was built from `fa32b31db` with the paper lighting changes;
thermal status stayed 0. Rates are completed canvas updates per second and
UI frames per second.

| Drag | 12 MP canvas | 24 MP canvas | UI |
| --- | ---: | ---: | ---: |
| Texture visibility | 59.8 | 55.6 | 83.1–88.3 |
| Light dial | 69.2 | 58.8 | 88.2–88.8 |
| Shows through paint | 68.3 | 60.9 | 88.9–89.1 |

Before, the same 12 MP drags updated the canvas 3.8 and 2.8 times per second.
Every Properties move applied the edit and then published the whole UI model,
about 2.5 ms and 8.9 ms on the render owner, so moves queued ahead of canvas
frames. Android now publishes a moving Properties gesture at most every 33 ms,
and always after its last move, while the canvas renders every frame. The same
change raises a 12 MP Exposure drag from 3.2 to 39.9 updates/s. The Layers
opacity field sends each value as its own edit and stays at 2.8/s. Raw reports
are in `artifacts/paper-android/final-*`.


## Vector layers

Measured 2026-10-20 on the MovinkPad 11 at `2567874a7`, built from `git archive`
(benchmark APK SHA-256 `5ca3906e…`, native library `b177594c…`), with
the Android vector benchmark and, for inking, the Android brush benchmark. The document is a
`crowded_vector_fixture` generated at that commit, 6000 × 4000, with 20,000
hatching paths on the edited Ink vector layer below a translucent Tones vector
layer, an empty Base paint layer and Paper hidden, at Fit (zoom 0.296) in the
default Sketch workspace with Stats and Navigator closed. **The panel ran at
90 Hz:** Adaptive refresh was switched on for the benchmark application after
every install.
Rows marked *round 3* were re-measured on 2026-10-20 on the round 2 and 3 tree
(`git archive e7cdd23412d7`, the same fixture generator) in alternating runs
against `2567874a7` where noted, and rows marked *round 4* on 2026-10-21 on the
round 2–4 tree (`git archive e2667d46`; the Outline width scrub on
`git archive a4027fb6`), each with a fixture generated from its tree; the
other rows are from `2567874a7`.
Each row has one 1.5 s priming gesture and three 5 s gestures (10 s for
inking), each undone; thermal status stayed 0. Presented rates join the canvas
SurfaceView's buffers to SurfaceFlinger presents; drag start is pen-down to the
present of the first frame submitted after the first move. Responses give the
first changed present and, where later, the present that completes the work.
Causes and proposed fixes for the misses are in [known gaps](known-gaps.md);
summaries and symbolized profiles are in `artifacts/vector-tablets-20261020/`.

| Row | Target | Measured | Result |
| --- | --- | --- | --- |
| G-Pen 24 px on the crowded layer, *round 4* | 90 | 163.9–178.4 completed updates/s, gap p99 10.1 ms; 168.5–176.5 on `e7cdd234` | **Met** |
| Pen-down 5 ms after committing a 195 ms line | 22 ms | First GPU completion p50 23.9–24.6, p95 32.8–35.5, max 38.6–41.3 ms | **Not met** |
| Move drag, 1 / 100 / 5,000 paths | 90, 100 ms start | 89.2–89.4 / 89.6 / 89.4 presented/s, p99 ≤11.5 ms; start 58–63 / 42–56 / 55–62 ms | **Met** |
| Scale with the Move frame, 100 / 5,000 paths | 90 | 89.6 / 89.4/s, p99 ≤11.4 ms; 5,000 settles 0.73–0.77 s after release | **Met** |
| Rotate with the Move frame, 100 / 5,000 paths | 90 | 89.6 / 88.6–89.0/s, p99 ≤11.5 ms | **Met** |
| Edit Points anchor drag, 1 / 100 paths selected, *round 4* | 90 | 89.4–89.6 / 89.6/s, p99 ≤11.4 ms; start 52–56 ms | **Met**; 62.2–62.4 / 59.8–60.0/s at `2567874a7` |
| Eraser: touched part / whole paths / up to intersection (64 px) | 90 | 89.4–89.6/s each, p99 ≤11.4 ms | **Met** |
| Properties Outline width scrub, 100 / 5,000 paths, *round 4* | 90 | 89.6 / 24.7–24.9 updates/s, p99 11.4–11.6 / 44.8–44.9 ms; 5,000 at 17.8–18.2 on `e7cdd234` | 100 **met**; 5,000 **not met** |
| Pan / pinch / rotate, no paths selected | 90 | 57.8–58.0 / 58.2–58.4 / 54.8–55.1/s, p99 22.4 / 33.5 / 22.5 ms | **Not met** |
| Same, 5,000 paths selected | 90 | 57.9–58.2 / 56.7–57.1 / 54.9–55.0/s | **Not met** |
| Fill inside a closed path | 100 ms | First change 32–64 ms, complete 100–111 ms | **Met** |
| Fill outside the paths (new layer below) | 250 ms | First change 0.80–0.81 s, complete 2.68–2.73 s | **Not met** |
| Commit after a 3 s line | No separate limit | Committed path presented 216–247 ms after pen-up | See the pen-down row |
| Undo of that line | 250 ms | 169–204 ms | **Met** |
| Merge Down onto a vector layer | 100 ms response | 316–331 ms | **Not met** |
| Merge Down onto a paint layer, from the notice | 100 ms response | 1.21–1.34 s; nothing changes on screen until it completes | **Not met** |
| Rasterize Layer | 100 ms response | 1.17–1.19 s; nothing changes until it completes | **Not met** |
| Frame that shows the finished Rasterize | Motion only | 231–251 ms CPU and 222–238 ms GPU | Not a motion row |
| Open the document | 4 s | Parsed 476–487 ms, first frame 746–849 ms, settled 1.80–1.91 s | **Met** |
| Paint-layer thumbnail after filling the whole Base layer | No limit | 3.78–3.83 s, polling every 120 ms like the Layers panel | Unqualified |
| Pan / G-Pen stroke while that thumbnail is pending | 90 | 55.7–55.8 / 89.6/s; 55.7–56.1 / 89.4–89.6/s without polling | No extra drops |

## Rotation snapping

Measured 2026-10-24 on Wacom MovinkPad 11, 6000 × 4000 reference photo,
thermal status 0 before, during and after three warmed five-second rotation
sweeps. Snapping holds within 3° and returns to free rotation by 10°.
The optimized candidate is based on `4a6abf44b`, benchmark APK SHA-256
`c3f340f3caa451588f7c664a1d667deeb1457ae8221740b7560f2cb6843f9a0a`.

The private app ran at 60 Hz although the panel supports 90 Hz. The existing
collector includes stationary snap holds and lacks per-sample camera transforms,
so its 59.698–59.706 total presents/s and 16.779–16.782 ms p99 gaps do not
qualify moving-frame rate or gaps. Viewport GPU p50 is 13.311–13.318 ms and
p95 is 14.073–14.098 ms. Rotate View drags remain unmeasured.
Evidence is under `artifacts/rotation-snap/android/performance/`.

## Native source preparation qualification

| Change | Affected work | Reference-device qualification |
| --- | --- | --- |
| Shared bounded preparation workers | Cold source/mip preparation, raster restoration and simultaneous windows | Not measured; existing motion results do not qualify this pool |

The [architecture](../architecture.md) defines the worker and queue bounds.
Warm canvas motion keeps its existing preparation and GPU paths.

## Canvas tab transitions

Measured 2026-11-02 on MovinkPad 11 at verified 90 Hz, thermal status 0,
release Rust and the same 6000 × 4000 paper drawings. Ten switches per arm
compare this transition with its refinement pause diagnostically disabled → enabled.

| Metric | Pause disabled → enabled |
| --- | --- |
| Fade presents/s | 12.72 → 22.59 |
| Presentation gap p99 | 200.94 → 89.31 ms |
| Showing → logical settled, median | 1273.31 → 1303.09 ms |

Both arms miss 90 Hz. Logical settlement means the backend reports no pending
work or edits, including background caches. On the same build and blue drawing,
one five-second steady pan has viewport GPU median/p99 14.865/16.618 ms;
fade samples have 20.211/22.400 ms, about 36%/35% higher. The fade adds a
full-surface held-image read and blend; it uses retained attachment loads while
pan uses FIFO clears, so the entire difference cannot be assigned to blending.
Reducing this additional cost remains follow-up work. The longer post-presenter
waits remain unattributed; these results do not qualify the fade's frame rate.
Raw runs: `/mnt/localssd/capycanvas7-issue24-impl/switch-transition-android/`.

## Wet and Watercolor display-consistency fixes

Measured 2026-11-23 against `9c2b6c3ea`, before the display-consistency audit
fixes, with ABBA blocks of three six-second contacts per arm at 512 px and
thermal status 0. Watercolor rows are main at `6061862ce`. Wet rows add the
near Wet kernels that compile without gathered taps; they were measured
together with parked Watercolor-only patches that Wet brushes never run. Raw
runs: `artifacts/wide-pen-stale-cells/brief26-trials/`.

| MovinkPad 11, 24 MP at Fit, 90 Hz | Control → main, completed updates/s |
| --- | --- |
| Watercolor Wash, near | 17.80 → 15.14 |
| Wet Watercolor, near | 17.30 → 14.73 |
| Wet Watercolor, fast pull | 2.00 → 1.83 |
| Wet Round | 41.09 → 39.93 |
| Opaque Gouache | 14.29 → 13.48 |

Every row misses 90 Hz on both builds. The remaining Watercolor loss comes from
the composite reading its near wetness band on every pixel, which the wet-edge
fix requires. A tiled composite that shared those reads was 22–47% slower on
these tablets and is parked in `artifacts/wide-pen-stale-cells/parked-lane-g/`.
Gouache now reads paint the control left out beyond the pages around its last
contact.

## Title-bar contrast glass

Measured 2026-12-13 on MovinkPad 11: control `7bf2c38057` → candidate
`83d7e8f36c`, dev-perf APKs, ABBA with three 6-second gestures per block,
thermal status 0. Medium transparency, light theme, tier photo at Fit,
Navigator closed. Rates are medians of six gestures per build; p99 is the worst
gesture.

| Row | Presented fps, control → candidate | p99 ms, control → candidate |
| --- | ---: | ---: |
| Pan | 69.82 → 69.81 | 22 → 22 |
| Pinch | 36.83 → 36.91 | 66 → 58 |
| Airbrush under the title bar | 90.97 → 90.89 | 11 → 11 |

Pan and pinch miss 90 fps on both builds. Raw runs:
`/mnt/localssd/titlebar-glass/sol/android-bench-f/`.

## Panel contrast glass

Measured 2026-12-13 on MovinkPad 11: control `8ba6f63688` → candidate: this change
on `8ba6f63688`, dev-perf APKs, ABBA with three 6-second gestures per block,
thermal status 0. Medium transparency, light theme, tier photo at Fit,
Navigator closed. Rates are medians of six gestures per build; p99 is the worst
gesture.

| Row | Presented fps, control → candidate | p99 ms, control → candidate |
| --- | ---: | ---: |
| Pan | 89.30 → 89.30 | 11 → 11 |
| Pinch | 88.15 → 88.15 | 11 → 11 |
| Airbrush under a docked panel | 90.65 → 90.56 | 11 → 11 |

Pan and pinch miss 90 fps on both builds. Raw runs:
`/mnt/localssd/titlebar-glass/r2/sol-final/part-c/`.

## Tool bubble glass

Measured 2026-12-19 on the XP-Pen Magic Note Pad (MNP1095), whose Mali-G57 MC2
matches the reference tablet: control `c53a528096` → candidate `2dc78c125e`,
the change later landed as `352bc1b830`, dev-perf APKs, ABBA with two 5-second
gestures per row per block, thermal status 0. Medium transparency, light theme,
tier drawing at Fit in Sketch with the brush and color bubbles out, Navigator
closed. Canvas pinch runs with the color bubble at 352 logical px; the resize
row pinches the color bubble up from 216 px. Rates are medians of four gestures
per build; p99 is the median of the gestures' p99 frame gaps.

| Row | Presented fps, control → candidate | p99 ms, control → candidate |
| --- | ---: | ---: |
| Canvas pinch | 71.39 → 72.29 | 64 → 67 |
| Color bubble resize | 62.98 → 66.50 | 100 → 56 |

Both rows miss 90 fps on both builds. Raw runs:
`/mnt/localssd/titlebar-glass/bubbleglass/sol/android/final-2dc78c125e/xppen/`.

## Glass dither without powers

Measured 2026-12-13 on XP-Pen MNP1095 (MovinkPad 11's Mali-G57; MovinkPad 11
was in use): control `a02dbac217` → candidate: this change on `a02dbac217`,
dev-perf APKs, ABBA with six gestures per build, thermal status 0, Medium
transparency, light theme, `capy-tier-24mp.jpg` opened as a drawing with one
empty layer, Fit, Navigator closed. Under the Hand tool, `GateInput pinch`
(about two cycles a second) pans with one finger instead of zooming, so this
row measures a pan: 88.19 → 87.59 presents/s.
Raw runs: `/mnt/localssd/titlebar-glass/r2/sol-dither/revised/stock/`.

## Canvas frame pacing

Measured 2026-12-13: `32693ab3d5` → `56c3f8b4ed` (one frame plan per refresh,
owner parked on the canvas worker). Private tier drawing at Fit, 90 Hz,
thermal 0, interleaved pairs in alternating order: eight per row, three for
Huion pan. Rates count SurfaceFlinger presents with artwork; gaps are between
them.

| Row | Artwork presents/s | Gap p95, ms | Gap p99, ms | Gaps ≥ 3 refreshes per 10 s |
| --- | ---: | ---: | ---: | ---: |
| Pan | 69.99 → 88.18 | 44.64 → 11.18 | 52.75 → 11.21 | 52.0 → 1.0 |
| Pinch | 41.30 → 48.39 | 55.81 → 44.65 | 66.97 → 66.96 | 128.0 → 104.0 |
| Huion pinch | 43.48 → 48.19 | 54.96 → 42.62 | 65.55 → 58.03 | 124.0 → 107.0 |
| Huion pan | 72.79 → 86.18 | — | 33.00 → 32.98 | — |

Huion Pencil first ink stays within 0.3 ms. The longest pinch gaps in both
builds (88–110 ms) come from swapchain re-creation mid-pinch and from one
frame whose GPU work finished about 110 ms after it was latched.

## Gallery open and close

Measured 2026-12-14 on MovinkPad 11: control `b681df8688` → candidate: this
change on `b681df8688`, dev-perf APKs, blocks in the order A A B B A with
eight opens and eight closes each, thermal status 0, light theme, Medium
transparency, the official `Tier-24MP.capy` tapped from the gallery and closed
with the header's Gallery button. Rates count the app layer's SurfaceFlinger
presents from release until 300 ms of quiet. Both builds miss the 85.5
presents/s floor; on both, a frame-clock phase anchored a few refreshes
ahead parks the interface compositor for about 40 ms after idle and when
the display rephases.

| Motion | Presents/s, median | Pooled p99 gap, ms |
| --- | --- | --- |
| Open | 35.91 → 36.31 | 55.86 → 55.89 |
| Close | 52.26 → 50.98 | 56.02 → 78.14 |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/`.

Pacing the gallery switch on the compositor's frame ticks, measured
2026-12-15 on the TCL 9491G as a 60 Hz stand-in for the MovinkPad 11:
control `44cfd2ffff` → candidate: this change, dev-perf APKs, blocks A B B A
with eight opens and eight closes each, light theme, Medium transparency,
`Tier-24MP.capy` opened into Sketch. Timing is level. The traces do not
record the switch's poses, so they cannot show the repeated poses this
change removes.

| Motion | Presents/s, median | New interface frames | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- |
| Open | 43.94 → 43.94 | 51 → 51 | 116.67 → 116.67 | 1258 → 1259 |
| Close | 49.56 → 49.41 | 29 → 29 | 50.00 → 50.00 | 630 → 629 |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/clock/tcl_9491g/`.

Painting the picture around the controls during the grow, easing the glass
in after landing and keeping glass continuous across the window edges,
measured 2026-12-15 on the TCL 9491G as a 60 Hz stand-in for the MovinkPad
11: control `44cfd2ffff` → candidate: these changes with the gallery clock
change, dev-perf APKs, blocks A B B A, light theme, Medium transparency,
`Tier-24MP.capy`, eight gallery opens and closes into Sketch and eight
Layers column opens and closes in Paint per block, rapid pinch in Paint.
The candidate's first block after install ran gallery opens at 35.34
presents/s against 53.91 in its second block and 44.16 and 54.00 in the
control blocks, which lowers its median. The other rows are level.

| Motion | Presents/s, median | New interface frames | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- | --- |
| Gallery open | 48.70 → 44.86 | 56.5 → 52 | 100.00 → 100.01 | 116.67 → 116.74 | 1254 → 1268 |
| Gallery close | 53.87 → 51.87 | 31 → 30 | 33.34 → 39.86 | 49.97 → 50.00 | 637 → 637 |
| Layers column open | 51.43 → 55.71 | 14 → 14 | 33.39 → 33.35 | 37.25 → 33.38 | |
| Layers column close | 55.39 → 55.86 | 19 → 19 | 33.37 → 33.36 | 33.39 → 33.39 | |
| Rapid pinch | 52.78 → 52.68 | | 83.32 → 83.31 | 100.01 → 100.03 | |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/landing/tcl_9491g/`.

Blending the contrast glass's step direction across its clipping band,
measured 2026-12-15 on TCL 9491G: control `706fef4756` → candidate: this
change, dev-perf APKs, blocks A B B A, light theme, Medium transparency,
`Tier-24MP.capy`, eight gallery opens and closes into Sketch and eight Layers
column opens and closes in Paint per block, three rapid pinches in Paint.
Timing is level.

| Motion | Presents/s, median | Pooled p99 gap, ms | Tap to settled, ms |
| --- | --- | --- | --- |
| Gallery open | 54.77 → 53.95 | 99.96 → 100.00 | 1240 → 1241 |
| Gallery close | 58.18 → 58.12 | 33.32 → 33.34 | 634 → 627 |
| Layers column open | 53.85 → 55.23 | 33.39 → 33.40 | |
| Layers column close | 55.70 → 55.87 | 33.42 → 33.34 | |
| Rapid pinch | 51.29 → 52.99 | 83.34 → 83.31 | |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/contrast/tcl_9491g/`.

Growing the opening picture beneath the panels to its full visible window
extent and weighting the workspace switcher's step by the surround,
measured 2026-12-15 on TCL 9491G: control `970c380cb8` → candidate: these
two changes, dev-perf APKs, blocks A B B A, light theme, Medium
transparency, eight gallery opens and closes into Sketch at Fit and eight
with the drawing zoomed in three steps per block, eight Layers column opens
and closes in Paint, three rapid pinches in Paint. Opening a drawing
presents more frames and settles sooner; the other rows are level. One
candidate column open had a 51.03 ms gap; its pooled p99 is level.

| Motion | Presents/s, median | New interface frames | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- | --- |
| Gallery open, Fit | 35.34 → 42.86 | 43 → 50 | 116.66 → 116.67 | 116.68 → 116.72 | 1309 → 1264 |
| Gallery close, Fit | 46.97 → 47.27 | 27.5 → 27 | 33.41 → 33.39 | 50.00 → 33.60 | 635 → 620 |
| Gallery open, zoomed | 34.05 → 42.25 | 41 → 49 | 116.67 → 116.67 | 116.67 → 116.77 | 1309 → 1259 |
| Gallery close, zoomed | 45.45 → 47.65 | 26.5 → 28 | 33.38 → 33.41 | 50.00 → 35.41 | 624 → 635 |
| Layers column open | 52.50 → 51.71 | 15 → 14.5 | 33.35 → 33.40 | 33.40 → 51.03 | |
| Layers column close | 55.72 → 55.72 | 19.5 → 19 | 33.36 → 33.38 | 33.48 → 33.40 | |
| Rapid pinch | 48.79 → 48.79 | | 100.03 → 100.01 | 133.36 → 133.34 | |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/seam-switcher/tcl_9491g/`.

Drawing ordinary glass bodies in the canvas presenter, measured 2026-12-15 on
TCL 9491G: control: the opening-picture and switcher changes on `970c380cb8` →
candidate: this change on top, dev-perf APKs, blocks A B B A, light theme,
Medium transparency, eight gallery opens and closes into Sketch at Fit and
eight with the drawing zoomed in three steps per block, eight Layers column
opens and closes in Paint, three rapid pinches in Paint.
All rows are level. One candidate gallery close had a 66.67 ms gap.

| Motion | Presents/s, median | New interface frames | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- | --- |
| Gallery open, Fit | 42.50 → 42.60 | 50 → 49.5 | 114.79 → 115.49 | 116.72 → 116.67 | 1267 → 1263 |
| Gallery close, Fit | 47.27 → 46.28 | 28 → 27 | 33.39 → 50.00 | 50.00 → 66.67 | 630 → 646 |
| Gallery open, zoomed | 42.25 → 42.36 | 49 → 49 | 100.00 → 116.17 | 116.67 → 116.73 | 1257 → 1261 |
| Gallery close, zoomed | 47.65 → 47.65 | 28 → 28 | 33.40 → 33.39 | 34.76 → 33.47 | 632 → 633 |
| Layers column open | 50.38 → 52.49 | 14 → 14 | 33.39 → 33.39 | 33.63 → 33.42 | |
| Layers column close | 55.72 → 55.72 | 19 → 19 | 33.35 → 33.37 | 33.37 → 33.41 | |
| Rapid pinch | 48.69 → 48.89 | | 100.07 → 100.02 | 150.00 → 133.33 | |

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/landing-a/tcl_9491g/`.

Drawing the glass of floating panels and drawers in the canvas presenter, with
the blur's interior clipping fixed, measured 2026-12-16 on TCL 9491G: control:
ordinary glass in the presenter (the rows above) → candidate: both changes,
dev-perf APKs, light theme, Medium transparency, `Tier-24MP.capy`. Overlap
floats Navigator half over the docked Layers panel, over canvas floats it clear
of every panel, and no float keeps it docked. The over canvas and no float rows
are blocks A B B A of an earlier candidate without the clipping fix. The others
are three control blocks around two candidate blocks: three rapid pinches and
three two-finger pans, 4 or 12 drags of the floating panel with the painting
still, eight Layers column opens and closes in Paint, and eight gallery opens
and closes into Sketch at Fit. All rows are level. Gallery opens take 20.3 ms
of GPU time per frame in every block of both builds.

| Motion | Presents/s, median | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- |
| Pinch, overlap | 58.99 → 58.88 | 16.85 → 16.78 | 66.68 → 66.69 | |
| Pan, overlap | 58.99 → 59.19 | 16.80 → 16.80 | 466.67 → 33.34 | |
| Pinch, over canvas | 58.99 → 58.99 | 16.93 → 16.83 | 66.66 → 66.67 | |
| Pan, over canvas | 59.29 → 59.38 | 16.81 → 16.78 | 33.38 → 33.29 | |
| Pinch, no float | 58.89 → 58.99 | 16.86 → 16.82 | 66.68 → 66.67 | |
| Pan, no float | 59.29 → 59.19 | 16.76 → 16.86 | 33.41 → 33.39 | |
| Drag the floating panel | 55.78 → 55.57 | 33.32 → 33.33 | 33.42 → 33.42 | |
| Layers column open | 52.50 → 52.50 | 33.41 → 33.38 | 33.52 → 33.42 | 350 → 350 |
| Layers column close | 55.71 → 55.71 | 33.35 → 33.35 | 33.38 → 33.46 | 315 → 312 |
| Gallery open, Fit | 42.85 → 42.68 | 100.00 → 100.00 | 116.68 → 116.67 | 1261 → 1263 |
| Gallery close, Fit | 47.27 → 46.78 | 33.42 → 49.98 | 50.00 → 50.02 | 632 → 630 |

Frames whose setup on the canvas thread took over 10 ms fell from 18 in 28
drags to none in 8. Both builds have a few gestures with four to six missed
refreshes (5 of 62 pinches and pans in the control, 4 of 72 in the candidates).
Most come from SurfaceFlinger waking about 1 ms before the last present fence
signals and skipping a refresh. The interface compositor's Vulkan submits
during an overlapped gesture fell from 588 to 169 in a pinch and from 589 to
153 in a pan. App GPU memory, control → candidate: 463.7 → 463.7 MiB at rest,
463.7 → 495.4 MiB overlapped, and 463.7 → 463.7 MiB two seconds after the
overlap ended.

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/landing-b1/tcl_9491g/`,
`landing-b1-fixed/tcl_9491g/` and `landing-b1-split/tcl_9491g/` beside it.

Opening drawings with the glass panels already in place, with the floating
brush editor as glass, measured 2026-12-16 on the TCL 9491G as a 60 Hz
stand-in for the MovinkPad 11: control `728c0aeff9` → candidate: this change
on it, dev-perf APKs, blocks A B B A, light theme, Medium transparency,
`Tier-24MP.capy`, twelve opens and closes per block and workspace. The glass
now fades in with the panels; an opening misses half a frame more in Sketch
and one more in Paint.

| Motion | Presents/s, median | Missed frames per run | Pooled p99 gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- |
| Open, Sketch | 42.86 → 42.25 | 20.4 → 20.9 | 100.00 → 116.67 | 1217 → 1214 |
| Open, Paint | 53.83 → 53.04 | 7.4 → 8.4 | 99.96 → 100.00 | 1197 → 1198 |
| Close, Sketch | 47.27 → 47.27 | 7.2 → 6.8 | 33.39 → 33.39 | 578 → 578 |
| Close, Paint | 58.12 → 58.18 | 1.5 → 1.0 | 33.34 → 33.34 | 594 → 583 |

In the same blocks, presents/s: brush editor open 58.18 → 58.23, Zen hide
54.30 → 54.44 and show 54.25 → 53.68, drawer open 58.00 → 55.56 with 1.1 → 1.2
missed frames per run, panel drag 56.89 → 56.84 and default pinch
50.89 → 52.09, with gaps over 25 ms down from 289 to 209.

Raw runs: `/mnt/localssd/titlebar-glass/transition/perf/tcl_9491g/`.

Giving each Gallery drawing one key from creation through save, fading the
Gallery over an outside file and keeping a closing unsaved drawing on its
paper, measured 2026-12-24 on the TCL 9491G as a 60 Hz stand-in for the
MovinkPad 11, which another session held: control `dd8d1955e2` → candidate:
these changes, dev-perf APKs, blocks A B B A with eight opens and eight closes
each, light theme, Medium transparency, `Tier-24MP.capy`. Timing is level and
every recorded flight kept its picture. An earlier revision of these changes
measured on the MovinkPad 11 (`082ab9aa5f` → `7f366509e0`) gave Gallery open
54.51 → 54.69 and close 57.53 → 57.58 presents/s.

| Motion | Presents/s, median | New interface frames | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- | --- |
| Gallery open | 42.50 → 42.74 | 60 → 59 | 116.67 → 116.67 | 116.67 → 116.73 | 1204 → 1211 |
| Gallery close | 46.75 → 46.32 | 34.5 → 35 | 49.99 → 49.99 | 50.00 → 50.03 | 650 → 665 |

Raw runs: `/mnt/localssd/titlebar-glass/ui17/sol/g-tcl/` and
`/mnt/localssd/titlebar-glass/ui17/sol/g-movink11/`.

Closing a drawing with a picture drawn from its artwork instead of a copy of
the canvas window, measured 2026-12-30 on the MovinkPad 11: control
`0df98582be` → candidate: this change on `ee1e438d59`, two commits before the
control. Dev-perf APKs, blocks B A A B with ten closes each into Sketch after
one warm-up close, thermal status 0, light theme, default settings. The small
drawing is 1,200 × 900. The close now waits for its picture; tap to settled
stays within the spread between blocks of one build, up to 27 ms.

| Motion | Presents/s, median | Pooled p99 gap, ms | Worst gap, ms | Tap to settled, ms |
| --- | --- | --- | --- | --- |
| Gallery close, small drawing | 62.5 → 63.2 | 22.4 → 22.3 | 33.5 → 22.6 | 600 → 597 |
| Gallery close, `Tier-24MP.capy` | 52.6 → 56.7 | 55.8 → 33.5 | 100.5 → 55.8 | 590 → 607 |
| Gallery close, `Tier-24MP.capy`, zoomed | 55.3 → 56.2 | 33.5 → 33.5 | 33.5 → 33.5 | 626 → 611 |

Raw runs: `artifacts/phone-ui/sketch-switcher/close-times/`.

## Drawer open and close

The MovinkPad 11 was unavailable, so this ran on TCL 9491G, which has the same
MT8781 and Mali-G57 MC2 but a 60 Hz panel; it cannot qualify the 90 Hz row.
Measured 2026-12-14: control `8229066e29` → candidate: this change on
`8229066e29`, standard dev-perf APKs, blocks A B B A with eight opens and
eight closes each, thermal status 0, light theme, Medium transparency,
`Tier-24MP.capy`, opening and closing the right rail's collapsed Layers tile.
Frames are counted as in the [low tier](low-tier.md#drawer-open-and-close).
The control showed unchanged interface frames again in 36 of 200 open and 29
of 157 close presents, and redrew once more after the drawer settled.

| Motion | New interface frames, median | Presents/s, median | Worst gap, ms | Settled after release, ms |
| --- | --- | --- | --- | --- |
| Open | 13 → 13 | 55.85 → 47.14 | 1950.09 → 33.39 | 1123 → 270 |
| Close | 19 → 18.5 | 56.24 → 55.70 | 1850.16 → 33.41 | 1125 → 275 |

Gallery open and close and the rapid pinch stayed level in the same blocks:
54.00 → 54.39, 58.23 → 58.20 and 54.49 → 54.79 presents/s.

Deleting split presentation kept this level against the change above, in
another A B B A on the same tablet: 14 → 14 new interface frames per open and
19 → 19 per close, worst gap 33.41 → 33.62 ms, and the rapid pinch at
54.38 → 56.58 presents/s with the same 50.00 ms p99 gap.

Raw runs: `/mnt/localssd/titlebar-glass/r2/flight-glass/milestone-a-amended/tcl_9491g/`.

Presenting finished motions at their end, measured 2026-12-23 on the same
TCL 9491G: main `072bd4747c` → `5d523efb41`, dev-perf APKs, eight alternating
pairs opening and closing the Brushes drawer, presents counted from
SurfaceFlinger. Both builds miss a frame in half of the trials, so both miss
the 57 fps floor on opening; the medians move in opposite directions.

| Motion | fps, median | Trials with a missed frame | Worst p99, ms |
| --- | ---: | ---: | ---: |
| Open | 58.11 → 56.00 | 4 → 5 of 8 | 33.34 → 33.35 |
| Close | 58.13 → 59.97 | 4 → 3 of 8 | 33.37 → 33.39 |

Three trials per build against main `58ac63dd40` held level: Brush page slide
60.01 → 60.00, settings bar crossfade 60.00 → 59.99, 12 MP pan
59.93 → 59.88 and the G-Pen 1024 px stroke's displayed rate 57.96 → 57.73.
Raw runs: `/mnt/localssd/titlebar-glass/ui17/sol/f-tcl/` and `f-tcl-row2/`.

## Menu open and close

Measured 2026-12-20 on the MovinkPad 11 (DTHA116, 90 Hz): main `8290b99a83`
(menus on their own popup surface) → in-window glass menus `3b58aa5857`, which
landed rebased with this change. Release APKs with a one-line damage probe,
four ABBA passes of six cycles each, 24 taps per motion per build, factory
density, thermal status 0, empty 24 MP drawing. Only frames that change the
visible menu count: main's popup surface, and in-window canvas presents with
menu damage. Counting every surface the app presents adds main's unchanged
canvas frames and overstates it by about 6 fps.

| Motion | fps, main → glass | p99 ms | Late frames |
| --- | ---: | ---: | ---: |
| Main Menu open | 72.5 → 72.6 | 22.4 → 22.5 | 23% → 23% |
| Main Menu close | one frame → 77.4 | – → 22.5 | – → 15% |
| "…" open | 82.2 → 76.6 | 22.3 → 22.4 | 9% → 16% |
| "…" close | 78.7 → 78.4 | 22.3 → 22.4 | 14% → 14% |

"…" open is lower in all four passes (3.1–7.9 fps). Late frames on both builds
follow late animation-frame requests on the UI thread, not GPU time; removing
most of the canvas redraw did not raise the rate. Raw runs:
`/mnt/localssd/menu-attr-r10/runs/r12-mp11/`.

Starting the next animated UI build when the compositor publishes a scene,
while the GPU has caught up, removes those late requests. Same method and
tablet, main `a0ad627387` → `986fccc91a`:

| Motion | fps | p99 ms | Late frames |
| --- | ---: | ---: | ---: |
| Main Menu open | 75.6 → 85.0 | 22.4 → 22.3 | 18% → 5% |
| Main Menu close | 76.9 → 83.3 | 22.4 → 22.3 | 16% → 8% |
| "…" open | 72.5 → 86.3 | 33.5 → 22.3 | 21% → 3% |
| "…" close | 76.1 → 88.3 | 22.3 → 22.3 | 18% → 1% |

The change is ahead in all 20 pass pairs. Raw runs:
`/mnt/localssd/menu-attr-r10/runs/speed3-mp11/`.

## Renderer memory fixes

Measured 2026-12-20: `c70a20b131` → `58d979c5c3` (display ledger owner,
closing stroke footprint, evicted window release, object source seats,
presented descendant windows). 24 MP tier document at Fit, Sketch workspace,
90 Hz, thermal 0, release Rust profile in a debuggable APK. Interleaved ABBA
passes: four per build, six for pinch and zoom. Rates count SurfaceFlinger
presents; stroke rows count presented frames, not completed updates.

| Row | Presents/s | Gap p99, ms | Late intervals |
| --- | ---: | ---: | ---: |
| Pan | 88.65 → 88.65 | 11.2 → 11.2 | 0.1% → 0.1% |
| Rapid pinch | 71.18 → 71.48 | 78.1 → 78.1 | 10.2% → 10.1% |
| Zoom in and out, 8×, four cycles | 81.93 → 82.05 | 22.3 → 22.3 | 2.7% → 2.7% |
| Zoom in and out, 61 MP drawing | 70.68 → 65.49 | 55.8 → 55.8 | 17.1% → 19.6% |
| G-Pen 1536 px | 35.40 → 35.49 | 44.7 → 44.7 | 99.9% → 99.9% |
| Round Watercolor 512 px | 9.95 → 10.00 | 156 → 151 | 99.2% → 99.3% |

No row moved beyond the spread between passes. The 61 MP zoom difference has
a 95% interval of −13.9 to +11.8 presents/s; control pass medians alone span
59.5–72.6.

Raw runs: `artifacts/flaky/motion-rows/`.
