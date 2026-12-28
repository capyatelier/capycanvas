# Source publication and licensing

[Technical documentation](../README.md)

Capy Canvas's original software and non-brand assets use `MIT OR Apache-2.0`:
recipients choose either license. Every workspace crate inherits this declaration
from the root manifest, and the About page reads that package metadata.
Keep both license texts, [third-party notices](../../THIRD_PARTY_NOTICES.md), and
the separate [branding terms](../../BRANDING.md). The names and designated capybara
mark are not included in the software license grant.

The MIT option enables broader downstream reuse, including GPLv2 projects, as
discussed in [Graphite's relicensing proposal](https://github.com/GraphiteEditor/Graphite/pull/4208).
It does not permit importing GPL-covered implementations into our permissively
licensed source. Nor does it change Apache-only dependency terms; downstream
consumers must assess their actual dependency graph. See
[Apache's compatibility guidance](https://www.apache.org/licenses/GPL-compatibility.html).

## Included assets and provenance

| Material | Origin and distribution terms |
| --- | --- |
| Application Rust, WGSL, web UI and tests | Project implementations, MIT OR Apache-2.0; the Oklab conversion exception is attributed separately. |
| `assets/icons/*.svg`, except the Zen mark | Original generic vector assets, MIT OR Apache-2.0. No GNOME icon set is vendored. |
| Four `assets/icons/layer-zen-*-symbolic.svg` files listed in BRANDING.md | Vector traces of owner-supplied capybara artwork; covered by the separate Capy Canvas Branding License. Looking up is the default app mark. |
| `assets/brushes/tips/*.png` | First-party brush tips; no scans, photos or other brush packs are used. The tips that `tools/build/brush-tips.py` names are drawn from noise and shapes; regenerate them with `python3 tools/build/brush-tips.py` (needs NumPy and Pillow). The `oil-r3-rosette-*`, `smarden-crumb-*`, `spott-blot-*`, `sumi-*`, `dry-ink-*`, `wet-sumi`, `split-edge-sumi`, `grainy-sumi`, `splinter-sumi*`, `splayed-sumi`, `fading-wash`, `split-liner`, `banded-ink*`, `charcoal-side`, `worn-nib`, `long-slab`, `ragged-dab`, `soft-slab`, `splayed-tufts`, `slab`, `vine-stick` and `wash-puddle-2` tips are procedural. The other tips were made by text-only image generation with no reference images, then cropped and levelled into 256×256 or 512×512 grey masks; they are not regenerated. The Kneaded Eraser, Chamois, Scrape, Torn Paper and Paper Towel tips are reshaped from those tips and from cloth folds made the same way. `sea-sponge-height-*` are the `sea-sponge-natural-*` tips with computed heights, and `toothbrush-mist-*` are drops picked from the other `toothbrush-*` tips. `assets/brushes/tip_previews.gray` and `texture_previews.gray` hold 64×64 previews of every built-in tip and stroke texture; rewrite them with the ignored `write_builtin_previews` test. |
| `assets/brushes/textures/*.png` | First-party stroke textures, 1024×512 grey height maps that repeat along the stroke (512 or 768 px high and up to 4096 px long for the textured erasers, 4096×256 for the Sumi and other ink brushes, 1024×1024 for `fading-wash.png`, `scuffs.png` and `veil-tooth.png` and 512×512 for `ruled-lines.png`, `worn-nap.png`, `worn-threads.png`, `hair-run.png`, `charcoal-drag.png`, `charcoal-tooth.png`, `pigment-pools.png`, `vine-tooth.png`, `worn-dots.png`, `drag-paper.png`, `grit-in-pools.png` and the ones that only stand in for Procreate's grains, which repeat both ways); no scans, photos or other brush packs are used. `spott.png`, `sumi.png`, `dry-ink.png`, `wet-sumi.png`, `split-edge-sumi.png`, `grainy-sumi.png`, `splayed-sumi.png`, `fading-wash.png`, `banded-ink.png`, `hair-run.png`, `charcoal-drag.png`, `ink-film.png`, `ink-pools.png`, `vine-tooth.png`, `split-hairs.png`, `scuffs.png`, `dry-tufts.png` and `veil-tooth.png` are procedural, from layered noise and procedural bristle streaks, `dot-screen.png` is a halftone formula, `worn-dots.png` is one with uneven dots, `ruled-lines.png` is ruled lines with a little noise, `worn-nap.png`, `worn-threads.png` and `charcoal-tooth.png` are `worn-patches.png`, `worn-linen.png` and `charcoal-hatching.png` with their grays remapped, `thick-oil-body-2.png` is `thick-oil-paint.png` with stronger ridges and joined along both sides, `brightling-loose-fringe-2.png` is a generated map with procedural breaks in its lines, `drag-paper.png` is `charcoal-tooth.png` with its grays remapped, `grit-in-pools.png` is `pastel-grit.png` gathered in the pools of `pigment-pools.png`, `drag-lanes-2.png` is two generated maps joined with layered noise, and `kneaded-eraser.png` and `scrape.png` add procedural streaks to generated maps. The others were made by text-only image generation with no reference images, then converted to grey, levelled, resampled and blended across the repeat seam; they are not regenerated. |
| `apps/layer-apple-gpu/iOS/AppIcon.png` | The App Store and Home Screen icon with the default mark. It is the mark in `#f6f5f4` at 880/1024 on `#767676`, the web icon's proportions, rendered with `resvg` and saved as RGB because the App Store rejects icons with an alpha channel. Covered by the Capy Canvas Branding License. |
| `assets/brush-previews/*.webp` | Runtime assets rendered from project presets by `crates/layer-bench/src/previews.rs`. Regenerate with `cargo run --release -p layer-bench -- --brush-previews`. No external reference images or fonts are used by that generator. |
| `assets/filters/filter_preview_tiles.rgba` and `assets/filter-previews/*.webp` | Runtime assets: procedural tiles from `crates/layer-render-wgpu/src/filter_preview_tiles_tests.rs` and each built-in filter rendered over them. Regenerate with the ignored `write_filter_preview_tiles` and `write_bundled_filter_previews` tests. No external reference images are used. |
| `assets/models/selection.bin` | The network behind Paint selection's Snap to edges, 4.4 MB: MobileSAM (Apache-2.0) trained further by the project and packed by `tools/selection-model/export.py` from `tools/selection-model/weights/selection.safetensors`. The training pictures are public domain, CC0, CC BY or MIT and listed in `tools/selection-model/sources/`; no picture is in the repository. Notices are in `THIRD_PARTY_NOTICES.md`. |
| `tools/selection-model/weights/start.safetensors` | MobileSAM's published weights at half precision, Apache-2.0: the starting point for training. |
| `assets/profiles/CGATS001Compat-v2-micro.icc` | Default input-only CMYK ICC profile from `saucecontrol/Compact-ICC-Profiles` (<https://github.com/saucecontrol/Compact-ICC-Profiles>), unmodified, CC0 1.0 Universal. `assets/profiles/CC0-1.0.txt` holds the upstream dedication; provenance and hash are in `THIRD_PARTY_NOTICES.md`. |
| `assets/starter-drawings/*.webp` | Public-domain paintings added to an empty gallery on first start, resized to at most 2732 px and saved as WebP. Katsushika Hokusai (died 1849), *The Suspension Bridge on the Border of Hida and Etchū Provinces*, c. 1830: Metropolitan Museum of Art JP2944, CC0 image DP141245, cropped inside the sheet edge. Lyubov Popova (died 1924), *Painterly Architectonic*, 1917, Museum of Modern Art 14.1958: public-domain photograph on Wikimedia Commons (`NY_Moma_popova_architectonic.JPG`), trimmed and brightened. Juan Sánchez Cotán (died 1627), *Quince, Cabbage, Melon and Cucumber*, c. 1602, San Diego Museum of Art: public-domain scan on Wikimedia Commons (`Sánchez_Cotán_(Bodegón_con_membrillo,_repollo,_melón_y_pepino).jpg`), colour-matched to the museum's own image. |
| `crates/layer-ui-kit/fonts/adwaita-sans/` | GNOME Adwaita Sans 50.0 upright and italic variable fonts, unmodified, SIL OFL 1.1. The upstream license is beside the faces. Release provenance, hashes and the complete notice are in `THIRD_PARTY_NOTICES.md`. |
| `crates/layer-ui-kit/fonts/noto-sans-*/` | Fallback faces for the shipped languages' scripts, SIL OFL 1.1: a Noto Sans CJK JP variable subset, Noto Sans Thai unmodified and a Noto Sans Math symbol subset, from Fedora 44 packages. Each license is beside its face. Regenerate the subsets with `python3 tools/build/ui_fonts.py` (needs `fonttools`). Provenance, changes and hashes are in `THIRD_PARTY_NOTICES.md`. |
| `assets/fonts/library/*.woff2` | The fonts that come with the app, packed as WOFF2; 215 of the 230 files are unchanged apart from that. `python3 tools/build/font_library.py ORIGINALS` makes the files and their list `crates/font-library/data/library.json` again from the downloads in `tools/build/font-library/sources.tsv` (needs the `fonttools` and `brotli` versions it names). A font we change gets a name of ours in `families.tsv`. |
| `assets/font-previews/*.webp` | Runtime assets: each of those fonts showing a few words of ours, until its own letters are drawn. Regenerate with the ignored `write_ready_made_font_pictures` test. |
| `assets/fonts/licenses/` | `credits.json` holds the version, authors, license and notices of each of those fonts and names its license texts beside it, copied word for word. Packaging puts them on the Credits page and fails when a font has no entry. |
| Oklab conversion functions | Adaptation of Björn Ottosson's MIT reference; exact notice and local modifications are recorded in `THIRD_PARTY_NOTICES.md`. |
| `crates/layer-psd/src/procreate/lzo.rs` | Adaptation of ProCraft's MIT OR Apache-2.0 LZO1X decoder; the notice is in `THIRD_PARTY_NOTICES.md`. |

The GPU UI embeds Adwaita Sans and the Noto faces that cover every shipped
language; native hosts use system fonts for other scripts. Ship the complete
font notices with every GPU executable, including standalone builds. Research documents link to
upstream documentation, papers and implementations. A reference is not a license
to copy its code, figures, screenshots, textures or other artwork.

## Adding dependencies

Add a dependency or vendored code only when the project cannot reasonably do
without it. After adding or updating one, run
`cargo deny --locked check advisories bans licenses sources` and add any required notice to
[third-party notices](../../THIRD_PARTY_NOTICES.md). Vendored crates follow the
[vendor rules](../../vendor/README.md).

## Publication checks

Automated scans and source review reduce risk; they are not a legal guarantee of
ownership or noninfringement. The branding policy reserves rights but does not
register trademarks; obtain legal review before relying on it for enforcement.
Repeat these checks before publishing:

1. Review `git diff --cached` and `git ls-files`. Do not include local credentials,
   absolute personal paths, browser profiles, machine-specific logs, screenshots
   or build outputs. Scan the exact staged tree for secrets, not just the working
   directory. Inspect binary metadata and provenance whenever an asset changes.
2. Install `cargo-deny` and run `cargo deny --locked check advisories bans licenses sources`.
   The allowlist checks build/dev dependencies and all platform targets. Missing
   licenses, unreviewed licenses and non-registry sources fail the gate. License
   expressions containing `OR` permit a choice; `AND` requires both terms.
3. Keep `Cargo.lock` tracked. Check dependency updates and preserve every required
   upstream notice; a successful allowlist check does not fulfill those obligations.
4. Run the [checks](testing.md) for every area, including the Wasm target.
5. Publish only the reviewed branch. When replacing history, preserve a private
   recovery copy outside the source checkout and verify that the public branch
   has only the intended root commit. New history does not erase old remotes,
   previously published commits or other people's clones. Rotate any exposed
   credential; a history rewrite alone cannot revoke it.

`artifacts/` is entirely local and ignored, including review PNGs, benchmark
reports, traces and historical baseline notes. Paths under that directory in
design documents describe local outputs, not files included in a fresh clone.
Build trees, generated Wasm bindings and local editor/agent state are
also ignored. The runtime brush previews and the iPad icon above are the
intentional exceptions for generated images: the frontends need the previews
without running a GPU generator at startup, and Apple builds need the icon
without an SVG renderer.

## Separate binary-release gate

This audit prepares the source repository, not an executable release. Native
packages and web bundles must ship the required notices for their exact Rust,
toolchain and system dependencies. System libraries retain their own terms,
including applicable LGPL requirements. Do not assume that our MIT option
relicenses them or satisfies redistribution obligations.
Review actual packaged contents before publishing binaries, WebAssembly bundles,
containers or vendored source archives.

CI checks RustSec advisories alongside licenses and sources. The advisory policy
has two exact maintenance-notice exceptions: the bounded stroke-recording
serializer and the decoder build-time macro. These do not suppress other
advisories for those packages. Review upstream security disclosures as well;
the advisory database does not contain every published implementation finding.

The [web packager](web-packaging.md) now generates a separate static distribution
with Wasm dependency/toolchain notices, branding terms and runtime path checks.
Those generated files stay in ignored `dist/`, not in the source repository.
Review its output whenever dependencies or bundled assets change; native binary
distribution remains a separate gate.
