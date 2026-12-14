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
  <a href="https://capycanvas.art/download/"><img src="docs/assets/badges/mac-app-store.svg" height="40" align="middle" alt="Download on the Mac App Store"></a>
  <a href="https://apps.microsoft.com/detail/9N1DDPKRFXHK"><img src="docs/assets/badges/microsoft-store.svg" height="40" align="middle" alt="Download from the Microsoft Store"></a>
</p>
<br>

Capy Canvas is free, GPU-accelerated painting and photo editing software.

This project started from the simple idea of using GPU shaders to simulate
physical media. Equations that model graphite rubbing on paper, or ink
soaking into the page. Wrapped in a customizable UI that can be as
minimal or complex as you like.

We want artists to build their own tools. We envision a world where painters
build their own brush engine, and photographers write their effect shaders.
While software may be AI generated, the tools should be used by humans.
Artists shouldn't have to wait for a software company to decide that their idea is worth
building.

That is why Capy Canvas is open source and forever free, and we want
this to be a community of builders and creatives.

## Sketch

*My first foray into the digital art world (like many others) was with Procreate
over a decade ago. Back when the apple pencil first came out, it was magic.
Even though the hardware was slow by today's standards, it was so well done
that it gave a real pen-to-paper feeling.*

This was the first time a drawing app was fully optimized for a mobile
device, using predictive pen tracking and GPU powered brush+rendering
engines. Then they dropped a clean and minimalist UI on top of it, which
then became the industry standard for all modern drawing apps.

> The *Sketch* workspace is a tribute to our roots. The place where
everyone starts out.

<p>
  <a href="docs/assets/sketch-workspace-light.webp#gh-light-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/sketch-workspace-light.webp">
      <img src="docs/assets/sketch-workspace-light.svg" width="1920" alt="An ink drawing of a train beneath a large tree in Sketch, with the drawing filling the screen and tools at the edges.">
    </picture>
  </a>
  <a href="docs/assets/sketch-workspace-dark.webp#gh-dark-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/sketch-workspace-dark.webp">
      <img src="docs/assets/sketch-workspace-dark.svg" width="1920" alt="An ink drawing of a train beneath a large tree in Sketch, with the drawing filling the screen and tools at the edges.">
    </picture>
  </a>
</p>

## Paint

*Once you get into proper comic/manga work, the simple tools don't cut it anymore.
Lasso fill is your best friend, and you learn to live with the necessary evil of masks.*

There are many tools out there for professional illustration workflows, CSP and
medibang are often what people learn first. And they are great, easy-to-use and
inuitive software. All you have to do is follow the process and it usually
turns out OK.

While they are true workhorses, they are slow, built for an era where all
rendering and compositing was done on the CPU instead of the GPU. So they never
were able to match the powerful, realistic paintbrush engines in modern apps
like Fresco and Rebelle.

> The *Paint* workspace brings simulated physical media to digital illustration.

<p>
  <a href="docs/assets/paint-workspace-light.webp#gh-light-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/paint-workspace-light.webp">
      <img src="docs/assets/paint-workspace-light.svg" width="1920" alt="An oil painting of a house by the sea at sunset in Paint, with brushes, colors and layers beside the canvas.">
    </picture>
  </a>
  <a href="docs/assets/paint-workspace-dark.webp#gh-dark-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/paint-workspace-dark.webp">
      <img src="docs/assets/paint-workspace-dark.svg" width="1920" alt="An oil painting of a house by the sea at sunset in Paint, with brushes, colors and layers beside the canvas.">
    </picture>
  </a>
</p>

## Photo

*Mobile devices are becoming more capable every day. It seems like OLED screens
are everywhere, and my old phone saves its images in P3 HDR
format by default. SRGB is a thing of the past.*

To this date, the only painting app that properly supports wide gamut HDR is
Krita. HDR is a complicated beast and is hard to get right. When you publish
HDR and wide-gamut images online, you need to control the gain mapping so
that it still looks good on SDR devices. Of course no photo editor is complete
without the all of the basics (proofing, effect chains, the whole enchilada)

> The *Photo* workspace enables stunning visuals for a new generation of wide-gamut screens.

<p>
  <a href="docs/assets/photo-workspace-light.webp#gh-light-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/photo-workspace-light.webp">
      <img src="docs/assets/photo-workspace-light.svg" width="1920" alt="A terrarium photograph in Photo, with the subject saved as a selection layer above the photo.">
    </picture>
  </a>
  <a href="docs/assets/photo-workspace-dark.webp#gh-dark-mode-only">
    <picture>
      <source type="image/webp" media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/photo-workspace-dark.webp">
      <img src="docs/assets/photo-workspace-dark.svg" width="1920" alt="A terrarium photograph in Photo, with the subject saved as a selection layer above the photo.">
    </picture>
  </a>
</p>

## Features

| Area | Features |
| --- | --- |
| [Watercolor](https://capycanvas.art/docs/brushes/wet-media/) and [blending](https://capycanvas.art/docs/drawing/blend-liquify/) | Live watercolor with wet and dry bleed, edge darkening and lifting; oil paint with paint load, color pickup and spectral mixing. |
| [Graphite and dry media](https://capycanvas.art/docs/brushes/dry-media/) | Pencil, charcoal, chalk, pastel and crayon on 38 papers, with tilt shading. |
| [Inking](https://capycanvas.art/docs/illustration/ink/) | Custom taper, smoothing, lasso fill, Flat All Areas, Enclose and Fill, and reference layers. |
| [Vector](https://capycanvas.art/docs/layers/vector/) | Pressure-sensitive vector lines, shape snapping, live shapes, editable points, vector fills and SVG export. |
| [Custom brushes](https://capycanvas.art/docs/brushes/tip-texture/) | Brush Settings with grain texture, color jitter and tilt dynamics; brushes up to 10,000 px. |
| [Layers](https://capycanvas.art/docs/layers/types/) and [selections](https://capycanvas.art/docs/selections/tools/) | Groups, clipping, masks, blend modes, fill layers and selection layers; lasso, color and tonal range selections and Quick Mask. |
| [Effects](https://capycanvas.art/docs/filters/adding/) | 57 live GPU effects, including halftone, crosshatch and painterly; gradient maps, .cube LUTs and multi-layer Liquify. |
| [Photo retouching](https://capycanvas.art/docs/retouch/dodge-burn/) | Frequency separation, dodge and burn, Healing Brush, Spot Healing Brush, Clone Stamp and on-image Curves. |
| [HDR color](https://capycanvas.art/docs/color-management/hdr/) | sRGB to ProPhoto RGB, 16-bit and 32-bit float, HDR gain maps, EXR, Proof Colors and CMYK export. |
| [Files from other apps](https://capycanvas.art/docs/files/open-save/) | Opens Photoshop (.psd, .psb), Clip Studio (.clip) and Procreate (.procreate) files with layers, masks and blend modes, and saves PSD. Imports brushes from Photoshop (.abr), Clip Studio (.sut, .sutg) and Procreate (.brush, .brushset). |
| [Workspace](https://capycanvas.art/docs/customize/workspaces/) | Zen mode, movable panels and buttons, workspaces you can export, shortcut presets from Photoshop, Clip Studio, Procreate, Krita, GIMP and Affinity, and a gallery for drawings and PSDs. |
| [Devices](https://capycanvas.art/docs/start/device-support/) | GPU-accelerated on iPad, Android, Windows, Mac, Linux and the web; pen buttons, drawing tablets and gamepads. |

## Building the engine

We wanted to build the fastest brush and rendering engine we could, aiming for
120+ frames per second with brushes thousands of pixels wide. And we want that
response with physical paint, live effects and HDR too.

We took our cue from game engines. The [brush engine](docs/engineering.md#brush-engine)
and layer compositor are built around shaders, on top of `wgpu`. Wet paint stays
on the GPU as the brush picks it up and mixes it into the next part of the stroke.
The [effects](docs/engineering.md#live-effects) run there too, and compatible
adjustments can share a shader instead of each writing out another image.

Of course a fast brush is only part of it. There may be hundreds of layers to
combine after every stroke. We [update the parts that changed](docs/engineering.md#incremental-composition)
and keep the rest. And a layer with a few marks on it only needs paint storage
for those areas. This matters when the same engine has to fit on a tablet.

We also want a brush or effect someone builds on Linux to work on the other
platforms. The [shared engine is written in Rust](docs/engineering.md#native-apps-and-shared-core)
and compiles for all of them, including the browser. The interface is part of
that shared code too: one GPU-drawn toolkit, with a thin layer per platform for
windows and input.

There is still performance work to do. The [measurements](docs/PERFORMANCE_TARGETS.md#where-we-stand)
show where we meet the targets and where we don't. The
[engineering whitepaper](docs/engineering.md) goes into the design, including
[color and HDR](docs/engineering.md#color-and-original-images).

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
| [`apps/`](apps) | `layer-linux-gpu`, `layer-windows-gpu`, `layer-android`, `layer-apple-gpu` and `layer-web-gpu` start the app on each shell. `layer-apple` (SwiftUI) remains until the Apple release switches. |

</details>

## License and branding

Original code and non-brand assets are licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), your choice. Contributions to those parts are
submitted under both licenses unless agreed otherwise.

The Capy Canvas and Capy Atelier names and capybara artwork have separate
[branding terms](BRANDING.md). Modified versions need their own branding unless
you have permission. Dependencies retain their own licenses; see
[third-party notices](THIRD_PARTY_NOTICES.md).
