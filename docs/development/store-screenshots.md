# Native store screenshots

[Developer guide](README.md) · [Linux](linux.md) · [Releasing](releasing.md)

`capycanvas-web` owns showcase artwork, scene recipes, the generation script and
published images. This repository supplies native capture helpers, which run
locally when refreshing the images; release runners do not need to render or
download them.

Store metadata generation, Windows CSV imports, Play listing uploads and Apple
preparation live beside the Flatpak orchestration in
[`capycanvas-web/site/scripts/store`](https://github.com/capyatelier/capycanvas-web/tree/main/site/scripts/store).
The website's `store/description.json` holds the store text in every language:
the description, its feature list, the credit line and the screenshot captions.
Each language's `store.ftl` here carries the same text for the Flatpak metainfo,
so change both together. Keep native capture code here; keep artwork and scene
values in the website's showcase recipe.

The capture harness poses each scene once in English, then steps through every
other language with `CAPY_CAPTURE_LANGUAGE_KEY`'s key
([environment](environment.md#ports-and-environment-variables)), shooting each
one without replaying the scene.

## Apple

The website's Apple handoff still reports `readyForUpload: false`; upload and
submission are separate. Its metadata command can independently prepare or save
selected draft localizations without submitting for review.

Mac App Store delivery uses the `mac-store` archive and `mac-store publish` in
[`release.sh`](../../apps/layer-apple-gpu/release.sh). Qualify it on a Mac before
selecting processed production builds in App Store Connect.

## Recipe format

Recipes are JSON with a `scenes` array. `--scene` selects one entry and is optional
when there is only one. IDs are unique lowercase slugs; source paths are absolute
or relative to the recipe file. The included workspace IDs are `painter`
(Sketch), `illustrator` (Paint) and `photographer` (Photo).

```json
{
  "scenes": [{
    "id": "painting",
    "source": "drawing.capy",
    "workspace": "illustrator",
    "steps": [
      {"type": "action", "action": {"type": "invoke", "command": "fit_canvas"}},
      {"type": "show_panel", "panel": "color"}
    ]
  }]
}
```

The native fixture validates the following steps:

| Step | Fields and behavior |
| --- | --- |
| `action` | `action`: a serialized [`UiAction`](../../crates/layer-ui/src/lib.rs), dispatched by the real workspace. |
| `frame` | `zoom`: logical pixels per document pixel; `focus`: `[x, y]` in document coordinates, centered in the canvas viewport. |
| `select_layer` | `name`: the exact, unique authored layer name. |
| `layer_visibility` | `name`, `visible`: change that authored layer's visibility. |
| `show_panel` | `panel`: a shared panel ID; show it and select its tab. |
| `effect` | `effect`: shared effect ID; `parameters`: parameter keys mapped to serialized [`EffectValue`](../../crates/layer-core/src/effects.rs) values. Inserts and selects an adjustment, then applies its values. |
| `wait_histogram` | Wait for exact composite histogram data when the scene exposes it. |

For example, an effect step can use
`{"type":"effect","effect":"vibrance","parameters":{"vibrance":{"kind":"number","value":35}}}`.
Use the current shared action and effect definitions; do not reproduce editor
rules in the website script. Keep the canonical artwork and scene values in the
website repository, with adapters for its Web and native captures as needed.

## Outputs and publication

`capture.json` records the selected scene, language, theme, source and executable
provenance, logical window dimensions, scale, camera, document and font checks.
`images/` contains the lossless PNG and a JSON sidecar with pixel dimensions,
alpha counts and the crop bounds. `session/` holds the job, build and runtime
logs for diagnosis. Failed runs retain their evidence. Keep these local files
under `artifacts/`; publish the reviewed image files from the website repository.

Use stable public HTTPS URLs and replace the images when needed. Git retains
their history; separate versioned URLs are optional. Software centers cache
images, so replacements may take time to appear. Preserve alpha if optimizing or
converting the PNGs, and inspect the result at its intended display size.

AppStream metadata references the published images by URL. Use an unlocalized
English fallback and localized image variants with `xml:lang`;
`tools/build/app_names.py linux` writes them from the English image. Map website
tags `pt-BR`, `zh-Hans` and `zh-Hant` to both `pt_BR` and `pt-BR`, `zh_CN` and
`zh-CN`, and `zh_TW` and `zh-TW`, while keeping the canonical website URLs
unchanged: libappstream 1.x matches only the hyphenated tag or the bare
language, and older software centers use the desktop locale. `zh_HK`, `zh-HK`,
`zh_MO` and `zh-MO` reuse the Traditional Chinese images. Generic `pt` and `zh`
cover the other Portuguese and Chinese locales and come last, because
libappstream picks the first variant that matches. Names, summaries,
descriptions, captions and keywords use the same locales. Use `gnome` for light screenshot
environments and `gnome:dark` for dark. GNOME Software can show both theme
variants, so each should stand on its own. Captions describe the
feature shown. Add and validate the final metadata after the image URLs are live.
See the [AppStream screenshot specification](https://www.freedesktop.org/software/appstream/docs/chap-Metadata.html#tag-screenshots)
and [Flathub screenshot guidance](https://docs.flathub.org/docs/for-app-authors/metainfo-guidelines/quality-guidelines#screenshots).

## Checks

```bash
python3 -m unittest discover -s tools/visual -p 'test_*store_capture.py'
```

Walk actual captures for every scene in both themes. Check every supported
language for missing glyphs, unexpected fallback text and clipped controls;
successful metadata validation cannot establish the composition's quality.
