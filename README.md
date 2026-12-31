<p align="center">
  <a href="https://capycanvas.art/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/capy-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/capy-light.svg">
      <img src="docs/assets/capy-light.svg" width="128" height="128" alt="">
    </picture>
  </a>
  <br>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/wordmark-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/wordmark-light.png">
    <img src="docs/assets/wordmark-light.png" height="30" alt="Capy Canvas">
  </picture>
</p>

<p align="center">
  <a href="https://capycanvas.art/">Website</a> ·
  <a href="https://editor.capycanvas.art/">Web Demo</a> ·
  <a href="https://capycanvas.art/docs/">Artist guide</a> ·
  <a href="docs/engineering.md">Engineering</a>
</p>

<p align="center">
  <a href="https://capycanvas.art/download/"><img src="docs/assets/badges/flatpak.png" height="40" align="middle" alt="Get it with Flatpak"></a>
  <a href="https://play.google.com/store/apps/details?id=art.capycanvas.editor"><img src="docs/assets/badges/google-play.png" height="40" align="middle" alt="Get it on Google Play"></a>
  <a href="https://apps.apple.com/app/id6819141246"><img src="docs/assets/badges/app-store.svg" height="40" align="middle" alt="Download on the App Store"></a>
  <a href="https://apps.apple.com/app/id6819141246?platform=mac"><img src="docs/assets/badges/mac-app-store.svg" height="40" align="middle" alt="Download on the Mac App Store"></a>
  <a href="https://apps.microsoft.com/detail/9N1DDPKRFXHK"><img src="docs/assets/badges/microsoft-store.svg" height="40" align="middle" alt="Download from the Microsoft Store"></a>
</p>
<br>

Capy Canvas is free, GPU-accelerated painting and photo editing software.

This project started from the simple idea of using GPU shaders to simulate
physical media. Equations that model graphite rubbing on paper or ink
soaking into the page, wrapped in a customizable UI that can be as
simple or complex as you like.

We want artists to build their own tools. We envision a world where painters
build their own brush engine, and photographers write their effect shaders.
While software may be AI generated, the tools should be used by humans.
Artists shouldn't have to wait for a software company to decide that their idea is worth
building.

That is why Capy Canvas is open source and forever free, and we want
this to be a community of builders and creatives.

## Sketch

*My first foray into the digital art world (like many others) was with Procreate
over a decade ago. Back when the Apple Pencil first came out, it was magic.
Even though the hardware was slow by today's standards, it was so well done
that it gave a real pen-to-paper feeling.*

This was the first time a drawing app was fully optimized for a mobile
device, using predictive pen tracking and GPU powered brush+rendering
engines. Then they dropped a clean and minimalist UI on top of it, which
then became the industry standard for all modern drawing apps.

> The *Sketch* workspace is a tribute to our roots. The place where
everyone starts out.

<p align="center">
  <picture>
    <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/sketch.webp">
    <img src="docs/assets/sketch-still.webp" width="1280" alt="A misty lake on a tablet and a phone. The tablet pulls out a color wheel while the phone picks a dark blue. The tools disappear on both, and the same ink circle is painted on both at once.">
  </picture>
</p>

## Paint

*Once you get into proper comic/manga work, the simple tools don't cut it anymore.
Lasso fill is your best friend, and you learn to live with the necessary evil of masks.*

There are many tools out there for professional illustration workflows, CSP and
MediBang are often what people learn first. And they are great, easy-to-use and
intuitive software. All you have to do is follow the process and it usually
turns out OK.

While they are true workhorses, they are slow, built for an era where all
rendering and compositing was done on the CPU instead of the GPU. So they never
were able to match the powerful, realistic paintbrush engines in modern apps
like Fresco and Rebelle.

> The *Paint* workspace brings simulated physical media to digital illustration.

<p align="center">
  <picture>
    <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/paint.webp">
    <img src="docs/assets/paint-still.webp" width="1280" alt="Short takes: pencil shading, watercolor bleeding, paint stripes mixing into new colors, thick paint, a moon under a halftone, and a flower painted through a kaleidoscope.">
  </picture>
</p>

## Photo

*Mobile devices are becoming more capable every day. It seems like OLED screens
are everywhere, and my old phone saves its images in P3 HDR
format by default. sRGB is a thing of the past.*

To this date, the only painting app that properly supports wide gamut HDR is
Krita. HDR is a complicated beast and is hard to get right. When you publish
HDR and wide-gamut images online, you need to control the gain mapping so
that it still looks good on SDR devices. Of course no photo editor is complete
without all of the basics (proofing, effect chains, the whole enchilada).

> The *Photo* workspace enables stunning visuals for a new generation of wide-gamut screens.

<p align="center">
  <picture>
    <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/photo.webp">
    <img src="docs/assets/photo-still.webp" width="1280" alt="A photo of a planted glass tank opens from a gallery of artwork. Curves and Bloom make it glow, and the gallery shows the brighter picture.">
  </picture>
</p>

## Features

| Area | Features |
| --- | --- |
| **[Brushes](https://capycanvas.art/docs/brushes/tip-texture/)** | Import from Photoshop (.abr), Procreate (.brush, .brushset) and Clip Studio (.sut, .sutg) · Live brush editor · Custom tips and textures · Dual brushes · 150+ built-in brushes · 10,000 px brush size |
| **[Paint](https://capycanvas.art/docs/brushes/wet-media/)** | Live watercolor with adjustable drying time · Wet-in-wet, glazing and lifting · Spectral pigment mixing · Double-loaded brushes · Oil, acrylic and gouache |
| **[Pencil and charcoal](https://capycanvas.art/docs/brushes/dry-media/)** | Graphite, charcoal, chalk, pastel and crayon · Tilt shading · Blending stump and kneaded eraser · 38 paper textures |
| **[Line art and flats](https://capycanvas.art/docs/illustration/ink/)** | Sumi ink and G-pens · Custom taper and smoothing · Gap-closing fill · Lasso fill · Automatic flatting · Reference layers |
| **[Vector](https://capycanvas.art/docs/layers/vector/)** | Draw and hold for clean shapes · Thicken, thin, smooth or redraw lines · Erase up to intersection · Editable points · SVG import and export |
| **[Layers](https://capycanvas.art/docs/layers/types/)** | 28 blend modes · Masks and clipping masks · Lock position and lock pixels · Align and distribute |
| **[Selections](https://capycanvas.art/docs/selections/tools/)** | Selection brush that snaps to edges · Magnetic lasso · Refine Edge for hair and fur · Select by color or tone · Quick Mask |
| **[Transform](https://capycanvas.art/docs/transform/move-transform/)** | Mesh warp · Perspective and distort · Multi-layer Liquify · Transform several layers at once |
| **Text and comics** | 151 fonts · Vertical text and furigana · Text warp and text on a path · Speech balloons · Screentones |
| **[Rulers](https://capycanvas.art/docs/drawing/ruler/)** | 1, 2 and 3-point perspective · Isometric and fisheye · Perspective matching from a photo · Symmetry · Ellipse and radial rulers |
| **[Effects](https://capycanvas.art/docs/filters/adding/)** | 50+ non-destructive effects · Halftone, crosshatch and pencil sketch · Bloom and film grain · Kaleidoscope · Animated effects |
| **[Photo](https://capycanvas.art/docs/retouch/dodge-burn/)** | Curves and adjustment layers · Frequency separation · Dodge and burn · Healing brush and clone stamp |
| **[Color](https://capycanvas.art/docs/color-management/hdr/)** | HDR · Wide gamut · 32-bit float · Gradient maps and LUTs · Soft proofing with ICC profiles · CMYK export |
| **[Files](https://capycanvas.art/docs/files/open-save/)** | Artwork gallery with folders and autosave · Import from Photoshop (.psd, .psb), Procreate (.procreate) and Clip Studio (.clip), with layers · Export layered PSDs |
| **[Pen and touch](https://capycanvas.art/docs/input/pen/)** | Pressure, tilt and rotation · Apple Pencil double-tap and squeeze · Erase, blend or lasso with your finger |
| **[Interface](https://capycanvas.art/docs/customize/workspaces/)** | Zen mode · Quick menus · Custom workspaces · Photoshop, Clip Studio, Procreate and Krita shortcuts · Same tools on phone, tablet and desktop |

## Building the engine

### Tiled memory model

Intelligently shuffles pixel data across VRAM, RAM and disk, to handle huge images on low-powered tablets with millisecond-level latency.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/engine/memory-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/engine/memory-light.svg">
    <img src="docs/assets/engine/memory-light.svg" width="880" alt="A gigapixel image is split into tiles. Tiles on screen are in VRAM, nearby and recent tiles are compressed in RAM, and the rest of the image and its undo history are on disk. Edits move down to disk and tiles coming into view move up. Undo stores only the tiles each stroke changed. A discrete GPU has separate VRAM and RAM budgets; unified memory has one budget.">
  </picture>
</p>

- Gigapixel images, split across VRAM, RAM and disk
- 116–120 fps pan and zoom on a gigapixel panorama, on a 120 Hz tablet
- Tiles nearest the view load first
- Blank canvas takes no memory
- Undo stores only the tiles that changed, and moves to disk
- Same design for unified memory and discrete VRAM
- Live memory budgets that leave room for other apps
- Under memory pressure, keeps the tiles that are slowest to rebuild
- Recovers from crashes and GPU driver resets with undo intact

### Fused shader pipeline

Runs brushes, layers and filters as fused GPU shaders, built for 120+ fps drawing, panning and zooming.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/engine/pipeline-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/engine/pipeline-light.svg">
    <img src="docs/assets/engine/pipeline-light.svg" width="880" alt="Pen samples become brush dabs on the CPU. On the GPU a brush shader paints the touched tiles, a layer shader blends them between cached images of the layers above and below, and one pass draws the canvas, glass and interface. Four filters run as one shader that writes the image once. Pencil strokes finish 156, 311 and 381 updates per second on a budget, a mid-range and a high-end tablet.">
  </picture>
</p>

- Front-buffer drawing for lower pen latency on eligible Android devices
- Pen prediction that draws ahead of the tip
- Pencil strokes at 120+ updates per second, even on a budget tablet
- Every brush runs in compute shaders, wet paint mixing included
- Adjacent filters, masks and opacity fused into one shader, to save memory bandwidth
- Filter sliders respond without recompiling a shader
- Cached layers above and below the active one, so a stroke on 32 layers costs the same as on 8 (Normal blend mode)
- One engine on Vulkan, Direct3D 12, Metal and WebGPU, written in Rust on `wgpu`

### Brush engine

Simulates pressure, paper grain and wet paint as you draw.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/engine/brush-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/engine/brush-light.svg">
    <img src="docs/assets/engine/brush-light.svg" width="880" alt="Dry contact in three steps. Touch: contact C grows as pressure p passes a threshold T made of tip profile R and paper depth d. Sweep: contact and pigment load L are integrated along the path under the tip into exposure E. Build up: exposure adds to dose D, and opacity is one minus the exponential of minus the dose. A sample stroke goes from grainy to solid as pressure rises. Watercolor: the brush pushes the water flow grid and exchanges paint with the paper grid; the paper sends its water depth, the flow moves water and paint, and the result is drawn into the layer. The flow solves momentum with gravity, viscosity, friction and the push of the brush; the paper uses a lattice Boltzmann step.">
  </picture>
</p>

- One contact model for pencil, chalk and ink
- Continuous pencil strokes, with no stamp spacing
- Tilt shading with the point, edge and side of the tip
- Stamp engine with up to 16 tip images and 100 stamps per step
- 25 brush properties driven by pressure, tilt, speed and direction
- Two full brushes in one stroke, wet or dry
- Color pickup across a 64×64 brush tip
- Kubelka–Munk pigment mixing
- Lattice Boltzmann watercolor
- Dark edges where washes dry
- Only wet tiles simulated
- Simulation paced by measured GPU time
- Adaptive stamp resolution, within 2/255 error

### ctk, our interface toolkit

Built from the ground up on GPU shaders, to run smooth animation and frosted glass panels at up to 120 fps from one codebase on desktop, mobile and web.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/engine/ctk-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/engine/ctk-light.svg">
    <img src="docs/assets/engine/ctk-light.svg" width="880" alt="Input goes to interface components or to the canvas engine. Artwork, its cached blur, contrast glass and controls meet in one final render pass. White text gets lost on plain blur over bright artwork. Contrast glass leaves dark areas as they are and tones bright areas down until the text reads. Shells cover Linux, Windows, macOS, iOS, Android and the web.">
  </picture>
</p>

- Canvas, glass and controls composited in one pass, so they always move together
- Non-linear contrast glass that keeps panel text legible over any artwork
- Blur that follows the canvas as it pans, instead of being recomputed every frame
- Layout engine that rebuilds only what changed
- Scrolling and panel animation on their own thread in native apps
- Frames start just before each display refresh, for lower input latency
- Multi-touch gestures, pen input and palm rejection
- 119 fps color panel drags on a 120 Hz tablet
- Screen reader and IME support on every platform

[Engineering whitepaper](docs/engineering.md) · [Performance measurements](docs/PERFORMANCE_TARGETS.md#where-we-stand)

## Contributing

The idea of artists building their own tools is something we want people to
actually try. Building a new brush engine involves the shared code; the
[brush guide](docs/internals/brushes.md#changing-a-brush) points to that.

We also need help with interface design and testing the app with actual drawings.
If a tool gets in the way of how you work, [tell us](https://github.com/capyatelier/capycanvas/issues)
what you were trying to do.

## Development

Painting requires a hardware GPU.

The [download page](https://capycanvas.art/download/) lists available builds.
To build from source, choose a platform in the
[developer guide](docs/development/README.md#build-a-client). It also covers the
checks to run when making changes.

## Package layout

<details>
<summary>Shared Rust crates and platform clients</summary>

Shared code lives in `crates/`, the apps for each platform in `apps/`.

| Package | Responsibility |
| --- | --- |
| [`layer-core`](crates/layer-core/README.md) | Artwork, undoable edits and `.capy` files. |
| [`layer-engine`](crates/layer-engine/README.md) | Pen input, brush dynamics and stroke generation. |
| [`layer-ui`](crates/layer-ui/README.md) | Shared tools, commands, editor state and layout. |
| [`layer-workspace`](crates/layer-workspace) | Saved workspace layouts. |
| [`layer-color`](crates/layer-color) | Color profiles and photo codecs. |
| [`layer-render`](crates/layer-render/README.md) | Engine-to-renderer contract. |
| [`layer-render-wgpu`](crates/layer-render-wgpu/README.md) | GPU painting, effects and composition. |
| [`layer-host`](crates/layer-host/README.md) | Storage, photo decoding and other platform services. |
| [`ctk`](crates/ctk) | The GPU UI toolkit: components, layout, input and accessibility, with `ctk-scene`, `ctk-render`, `ctk-runtime` and `ctk-loop` beneath it. |
| [`layer-ui-kit`](crates/layer-ui-kit), [`layer-ui-app`](crates/layer-ui-app), [`layer-ui-owner`](crates/layer-ui-owner) | Capy's components, its screens, and the loop that runs the editor behind them. |
| `ctk-wayland`, `ctk-win32`, `ctk-android`, `ctk-apple`, `ctk-web` | One shell per platform: windows, native input and system services. |
| [`layer-bench`](crates/layer-bench/README.md) | GPU benchmarks and brush previews. |
| [`apps/`](apps) | `layer-linux-gpu`, `layer-windows-gpu`, `layer-android`, `layer-apple-gpu` and `layer-web-gpu` start the app on each shell. |

</details>

## License and branding

Original code and non-brand assets are licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), your choice. Contributions to those parts are
submitted under both licenses unless agreed otherwise.

The Capy Canvas and Capy Atelier names and capybara artwork have separate
[branding terms](BRANDING.md). Modified versions need their own branding unless
you have permission. Dependencies retain their own licenses; see
[third-party notices](THIRD_PARTY_NOTICES.md).
