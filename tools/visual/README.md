# Shared visual comparison tools

These tools compare captures of the native clients at the same viewport, scale,
theme, document and workspace.

| Tool | Purpose |
| --- | --- |
| `compare.py` | Full-image comparison of two PNGs. |
| `phone_audit.py` | Paired GTK/Web phone allocations, or native captures against a reference manifest, with a reference, candidate, difference sheet. |
| `check_color_wheel.py` | Checks sampled color-wheel pixels against the shared Rust picker. |
| `check_icon_paints.py`, `check_control_colors.py` | Flat-fill checks for icon and control-color fixtures. |
| `tool_action_fixture.py` | Builds the tool-action fixture from an inventory. |
| `mac-capture.swift` | Captures the frontmost Mac editor window. |
| `ui_motion.py` | Summarizes GTK compositor recordings: where pixels change more than once. |

Set up the Python environment once, and check the comparator after changing it:

```sh
python3 -m venv artifacts/ui/parity/python-env
artifacts/ui/parity/python-env/bin/pip install -r tools/visual/requirements.txt
artifacts/ui/parity/python-env/bin/python -m unittest discover -s tools/visual
```

## GTK motion recordings

`native_ui_motion_recording` paints stripes behind the panels, then records
every composited frame while it switches Sketch, Paint and Photo, opens and
closes Paint's right column and selects a tab. `record_start` and
`record_stop` events in `native-input.js` drive the recording.

```sh
LAYER_NATIVE_CAPTURE_DIR=$PWD/artifacts/ui-motion/run CAPY_NATIVE_TEST_THEME=light \
  bash tools/performance/workspace-motion.sh gtk --native-test=native_ui_motion_recording --native-storage
python3 tools/visual/ui_motion.py artifacts/ui-motion/run artifacts/ui-motion/report
```

Each recording gets a contact sheet, a heatmap of pixels that changed once
(green), twice (yellow) or more (red), and `report.json` with frame times from
the pointer release. A layout change should appear in one frame; repeated
changes are expected only for the pressed control, tooltips and live data.

## Comparing images

```sh
artifacts/ui/parity/python-env/bin/python tools/visual/compare.py \
  artifacts/ui/parity/web-light-1376x1032@2x.png \
  artifacts/ui/parity/native-ipad-light.png --output artifacts/ui/parity/comparison
```

The comparator honors declared orientation, converts embedded ICC profiles to
sRGB, requires opaque inputs of
equal pixel size, and compares every pixel. It writes the raw difference, an
amplified heatmap, a 50% overlay and JSON statistics, and exits with status 1 on
failure. It never rescales, crops or masks.

GTK window captures record negotiated `colorimetry` (primaries, transfer,
matrix and range as GStreamer enum values) in their existing same-stem JSON.
Set `LAYER_NATIVE_CAPTURE_SDR=1` for GTK comparisons through `workspace-motion.sh`: it disables GTK color management and declares `pixel_encoding: gamma22-on-srgb`, whose SDR output mapping the comparator inverts, while retaining negotiated stream colorimetry and leaving performance runs unchanged.
For BT.709/gamma2.2 RGB
captures with full or unspecified range, the comparator verifies the paired
ICC profile's three single-gamma TRCs and D50-adapted sRGB colorants before
using that same ICC transform for both images. Single-gamma `curv` and type-0
`para` tags must encode 2.2 within their fixed-point rounding. The colorants
match [Skia's ICC fixed-point sRGB matrix](https://raw.githubusercontent.com/google/skia/main/include/core/SkColorSpace.h)
within one s15Fixed16 unit. Unsupported declarations or mismatched profiles
are refused. Undeclared untagged captures retain the reported sRGB assumption;
older captures must be regenerated to record their encoding. PNG pixels and
profiles are never changed by the capture metadata writer.

Phone captures use a PNG and a same-stem allocation JSON from the existing GTK
capture tests or Web's `--phone-audit` journey.
GTK exports page allocations only for dialogs owned by its page presenter.
Compact alerts keep their window capture without claiming a missing page.
Compare one matched state with:

```sh
python3 tools/visual/phone_audit.py gtk/state.allocations.json web/state.allocations.json --output artifacts/phone-audit/state
```

`--reference manifest.json --candidate <dir>` pairs capture JSON from any host by family, state, case, theme, text size and fixture, writes a comparison sheet per complete key and an `index.md`, and lists captures without a reference as missing. Web phone-audit `index.json` supplies this reference manifest; DPR 2/3 cases use names such as `402x874-light@3`.

The allocation report requires matching state, viewport, DPR, theme, text scale
and preset. It lists missing elements and every rectangle differing by more than
one pixel, using actual widget allocations or DOM bounds. A gated host, empty
inventory or unavailable state cannot pass. Pixel comparison remains exact and
color-managed; `sheet.png` contains GTK, Web and the raw difference at their
original size. Review raster differences separately from allocation differences.
Native window-control reservations and the GTK window-move band are reported
separately from shared geometry. Pixels are never excluded. Use GTK's
`LAYER_PHONE_DECORATION_LAYOUT=:` for a reference without native buttons.

Pass two capture directories to compare a matrix. The tool pairs state,
viewport, theme, DPR, text scale and preset, rejects duplicate keys, and reports
unpaired states. Web's `index.json` unreachable states and GTK's `index.json`
failed cases prevent a matrix pass even when the available images match.

- **UI acceptance is perceptual.** Review matched pairs at normal viewing size.
  Fix visible workspace/canvas mismatches; record intentional native styling in
  menus, dialogs and settings. Imperceptible raster differences are acceptable;
  do not add complexity merely to reduce pixel error.
- **Comparator results stay exact.** Preserve raw images and failures; never
  loosen tolerances to obtain a pass or report perceptual acceptance as exact
  equality. Geometry alone does not establish visual equivalence. Keep exact
  artwork, Undo/Redo and specified-color assertions; tolerance options are exploratory.
- **Rotation only for a known raster orientation.** `simctl io screenshot` can
  keep a portrait raster for a landscape editor without an orientation tag; pass
  `--candidate-rotation 90`, `180` or `270` for that case only, never to hide a
  layout difference.
- **Inspect each pair first.** A permission dialog, tooltip or other window over
  the editor makes the capture invalid. Keep captures and reports in ignored
  `artifacts/`; they can hold device metadata.
- Keep each platform's pair separate: an iPad comparison says nothing about Mac.

## Full editor captures

- **GTK store images.** The [native capture helper](../../docs/development/store-screenshots.md)
  reads website-owned scene recipes and captures a real window in an isolated
  Wayland session, including the GPU canvas, native shadow and transparency.
  It supports both themes and every registered app language.

- **Mac.** Open the built app and capture its frontmost editor window, including
  the composited Metal canvas. It needs Screen Recording permission. Use the
  printed logical size and the app's theme for the comparison capture. Mac menus live
  in the OS menu bar; keep that difference in the report.

  ```sh
  DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer \
    xcrun swift tools/visual/mac-capture.swift artifacts/ui/parity/mac
  ```

- **iPad and Mac tests.** `EditorLaunchTests/testCompleteEditorCapture` attaches
  `complete-editor-initial` and its geometry from a fresh workspace library,
  after the canvas and Navigator are live. Debug-only `CAPY_CAPTURE_PROBE` makes the fixture
  wait for visible layer thumbnails.

Use direct editor actions and canvas-output checks for behavior; reserve UI
automation for targeted input and lifecycle regressions.
