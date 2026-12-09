# Text in a Capy drawing

[K] **Agreed design for saving text; not implemented yet.** One Text leaf places one frame of one story. A text layer is a vector object with one such leaf. Paint its saved result on open. Research and review notes are local files under `artifacts/text-research/`.

- **V** = outer vector tag. **S/D/C/P/F/R** = local sets for story/font/character/paragraph/frame/result.
- **S7.1** = span kind 1 in S7. **R2** = the result's stamp field.
- **[S]** = sourced behavior. **[K]** = proposed contract or estimate, including all catalogs/examples. Appendix sketches have no assigned numbers.

## 1. Registry

[S] Today's vector ledger ends at kind 4 and tag 14. Vector objects own local IDs, front-to-back records and indexed slots. [Ledger](../../crates/layer-core/src/package/vector_numbers.tsv) · [Vector framing](../reference/capy-package.md#vector-records)

| Kind or tag | Owner, flags/class | Payload and absence |
|---|---|---|
| Kind 5 Text | drawable leaf, 0 | Nonzero local ID. V15/16/18 mandatory. |
| Kind 6 CharacterContents | Text style, 0 | Anonymous ID 0, empty properties. Run contents paint here. |
| V3 style (existing) | Text, Nested 12 | Ordered anonymous Fill/Stroke/CharacterContents. Exactly one Contents. Absent = Contents alone. |
| V4 hidden, V5 name, V6 locked (existing) | Text, Data flags 0, 3, 3 respectively | As on Path: hidden/locked are u8 flags, name is UTF-8. Defaults false/empty/false. Name and locked are ignorable and copy-safe. |
| V15 story, V16 result | Text, Slots 8 | Each exactly one object slot to the corresponding typed resource. |
| V17 placement | Text, Data 0 | M frame-local → object px; identity. |
| V18 frame | Text, Data 0 | F Set, mandatory. |
| V19 media | Text, Slots 8 | Ordered object slots addressed by local media key; empty. |
| V20 originals | Text, Slots 8 | Ordered original-format capsule slots; empty. |

[K] All new numbers clear ignorable/copy-safe bits. Optional fields have required semantics when present. Layer visibility, locking, effects and stacking stay with the surrounding object/occurrence.

| Resource string key | Decoded payload |
|---|---|
| `capy.text-story/1` | S Set. Immutable content independent of placement. |
| `capy.text-result/1` | R Set. One frame's layout, ink and deduplicated outlines. |
| `capy.text-source/1` | U format (0 PSD/PSB, 1 SVG, 2 AI, 3 KRA, 4 CLIP, 5 XCF, 6 Affinity), U role (0 object/markup, 1 shared tables, 2 original file), Blob exact source bytes. V20 supports first-ship PSD import. |

[K] Resource type strings have no numeric flags or classes. Use package descriptors/CRC. Raw encoding has empty data. capy.lz4-bytes/1 and capy.deflate-bytes/1 use only decoded_bytes (canonical decimal string). Verify stored CRC, exact decoded size and consumption. Write raw or smaller LZ4. Images and layer fallbacks reuse capy.image/1. [Codec names and framing](../reference/capy-package.md#resources-and-packs)

## 2. Grammar and admission

| Symbol | Bytes |
|---|---|
| U, E, B | Minimal unsigned LEB128 u64; one-byte enum in listed order from 0 unless explicit; byte 00/01. Counts use U; indices are zero-based U. |
| Q, H, XY, M | Finite IEEE binary64/binary32 LE; zero is +0. XY = two Q. M = six Q xx,yx,xy,yy,tx,ty: x′=xx·x+xy·y+tx, y′=yx·x+yy·y+ty. X right, y down. V17 invertible, visual M may collapse. |
| Raw, Blob, Str, Tag4, Hash | Raw fills extent. Blob = U byte length + bytes. Str = Blob strict UTF-8, Tag4 = four printable ASCII bytes, Hash = raw 32-byte SHA-256. |
| List, Opt, Range | U count then rows; B then value for 01; U start,U length respectively. Ranges are half-open on UTF-8 scalar boundaries. Tuples in order, no padding. |
| Set | Unique tags strictly ascending through extent. Local Attr = U(number << 5), U byte length, payload (Data flags 0). Positional Set = Blob(Set) once. Outer Slots payloads contain U entries to extent without count. |
| L, LA | L = E px/em/fraction + Q. LA = Opt(L), 00 auto. Em uses the affected run's effective C2. Only F4/F5 admit fractions (1 = complete path length). They admit px and forbid em. Px-only lengths use Q. |
| Geo, paints | Existing 1/256-px path geometry and first-to-last anonymous Fill/Stroke stream. Color, width, cap, join, miter and width-profile encodings follow the package. Positional paints = Blob(paints). |

[K] **Paint references.** C3/R8 resource paints forbid object-local references at every nesting depth. Items-class tags there are invalid. Any future Slots-class paint tag indexes **V19 media**: key → V19 entry → this object's slot → target. No raw object-slot index, item ID or portable ID in resource bytes. V3 is an object record and uses ordinary package rules.

[K] **Writer.** Omit optional typed defaults. A zero L in any permitted unit denotes its field's default, including inside LA. Readers accept it as valid redundancy; writers omit the field, or the trailing L in an S7 payload. Preserve explicit OT zero, manual zero kern and fixed leading equal to auto. Merge adjacent equal runs. Intern by canonical row value in first-use order (§§3,6), remapping all keys together. Number V19 by first use traversing S,F,R and nested paints in field/list order; reuse resolved targets. Sort V20 by role, format, bytes; remove duplicates. Preserve opaque object slots. Canonicality concerns decoded bytes with equal identities.

| Reader outcome | Conditions |
|---|---|
| Valid redundancy | Accept explicit defaults, mergeable S5 runs and unused/duplicate interned rows. Validate first, then normalize/remap in memory. Keep span identities, repeated draws and saved ink. Opening never writes. |
| Unsupported | Unknown required kind/tag/variant/unit/encoding, reserved bit, wrong vector owner, supported-work limit exceeded. Use §8. Unknown OT tags and unavailable fonts are valid. |
| Invalid | Encoding or structural fault: corrupt CRC/extent, nonminimal U, nonfinite/negative-zero float, bad UTF-8/B, wrong known flags, unordered/duplicate Set tags, missing required property, impossible operand, run sum, range, key or topology. |
| Admission bounds | Decoded S ≤16 MiB (S1 ≤4 MiB), R ≤64 MiB, capsule ≤256 MiB, distinct text assets ≤512 MiB. ≤65,536 styles/faces per table, ≤1,048,576 per other list and each frame's segments/clusters/instances. ≤4,194,304 expanded draw/curve operations per frame. Bound arithmetic before allocation; package/image limits also apply. |

## 3. Story, typography and fonts

[K] A dash means mandatory. Unlisted mask bits are unsupported.

| S | Value and default |
|---|---|
| 1 text | Mandatory Raw UTF-8, no Unicode normalization. Preserve controls, spaces, selectors and ZWJ. Import CRLF/CR/U+2029 as LF using an in-memory offset map. For V20 replay, reconstruct the map from the capsule's exact source bytes. LF ends a paragraph; U+2028 forces a line. |
| 2 fonts, 3 characters, 4 paragraphs | Mandatory List(Blob(D)), List(Blob(C)), List(Blob(P)) respectively. |
| 5 runs | Mandatory List(U positive byte length,U C index). Cumulative boundaries align to scalars and sum exactly to S1 including separators. Empty story has zero runs. |
| 6 paragraphRows | Mandatory List(U P index,U insertion C index), exactly LF count+1 including empty/trailing paragraphs. Each LF belongs to its preceding paragraph. |
| 7 spans | List(E kind,Range,Blob payload), default empty. Pair and letter in §4. Adjacent marked units retain identity. |
| 8 writing | E horizontal-tb/vertical-rl/vertical-lr, default horizontal-tb. Independent of P3 bidi direction. |

[K] Visit each paragraph's P, insertion C, then runs; intern fonts on first C use. S5 needs only length and C: they partition all source bytes, while new semantics extend C or add spans. S6 needs only P and insertion C, including for empty paragraphs.

| D | Font descriptor | Default |
|---|---|---|
| 1 family | List(Str), ≥1 nonempty family, in preference order | — |
| 2 subfamily, 3 PostScript, 4 version | Each Raw nonempty UTF-8 | unknown |
| 5 weight, 6 width | Q in [1,1000], Q positive ratio of normal width | 400, 1 |
| 7 slant | E upright/italic/oblique; oblique alone adds Q signed radians strictly between −π/2 and π/2 | upright |
| 8 index, 9 digest | U face index, Hash entire original font file | 0, unknown |
| 10 catalog | Raw immutable Capy face ID, 1–128 ASCII lowercase letters/digits/dot/hyphen, first alphanumeric | none |

| C | Character attribute | Default |
|---|---|---|
| 1 face, 2 size | U S2 index; positive Q px | —, 16 px |
| 3 paint | Raw ordinary paints. An explicit empty stream means invisible ink. | one opaque encoded sRGB black Fill |
| 4 language | Raw BCP 47 ASCII, canonical lowercase | und |
| 5 tracking | Signed L px/em between typographic clusters | 0 em |
| 6 kerning | E metrics/optical/off. Manual pair overrides use S7.0. | metrics |
| 7 leading | LA positive px/em; zero normalizes to auto = P8 × C2 | auto |
| 8 baselineShift | Signed L px/em, positive towards ascent (§5) | 0 px |
| 9 scaleX, 10 scaleY | Each Q positive ratio in glyph-local horizontal/vertical axes | 1 each |
| 11 caps, 12 scriptPosition | E normal/uppercase/small-caps/lowercase/capitalize; E normal/superscript/subscript. Map changed display text back to S1. | normal each |
| 13 synthesis, 14 decoration | Separate u8 masks. Faux bold=1, faux italic=2; underline=1, overline=2, strike=4. | 0 each |
| 15 orientation | E mixed/upright/sideways in vertical writing | mixed |
| 16 features, 17 axes | List(Tag4,U≤2³²−1); List(Tag4,H design coordinate). Unsorted unique tags are valid redundancy. Duplicate tags are invalid in either list. Write in ascending tag-byte order. Missing feature follows shaping defaults. Keep original requests when evaluating a substitute. | empty |
| 18 opticalSize | E auto/font-default. An explicit opsz in C17 overrides it. | auto |

| P | Paragraph attribute | Default |
|---|---|---|
| 1 alignment, 2 lastLine | E start/end/center/left/right/justify; P2 applies to the final line of a justified paragraph. Point/path anchoring also uses P1. | start each |
| 3 direction | E auto/ltr/rtl. Auto uses first strong character, otherwise LTR. | auto |
| 4 firstIndent, 5 startIndent, 6 endIndent | Each signed Q px. FirstIndent adds to startIndent on the first line. | 0 px each |
| 7 paragraphSpace | Two Q nonnegative px, before then after | 0 px each |
| 8 autoLeading | Positive Q multiplier for C7 auto | 1.2 |

[K] **Font resolution.** Try digest/index, verified catalog face, exact PostScript/axes, families/style, then language-ordered script fallback with coverage. A different known digest means substitution. Keep requested D; record actual face/axes/reason in R3. Ship identical open Latin fonts including a comic face. On first CJK use, fetch only from Capy's authenticated catalog (ID, digest, length, index, coverage, license, Capy-hosted path). Verify bytes on a worker and register privately. Offline display uses R8. [Font identity](https://learn.microsoft.com/en-us/typography/opentype/spec/name) · [Capy notices](../../THIRD_PARTY_NOTICES.md)

## 4. Spans and frames

[K] S7 targets nonempty source byte ranges before casing, shaping and bidi. Order by start ascending, end descending, kind ascending. Pair seams are unique, letter targets are disjoint; different kinds may overlap. Never coalesce marked units.

| Span kind | Payload and meaning |
|---|---|
| 0 pair | U seam relative to start, then a trailing signed L (px/em) of the left unit's run. Two adjacent shaping units in one paragraph; seam is their internal scalar boundary. The span replaces automatic pair kerning; an absent L means manual zero. |
| 1 letter | M, then a trailing signed L (px/em) for advance delta of the target's leading run. Absent L means zero. One cluster or isolatable optional-ligature component. M pivots at baseline origin in the inline/descent axes of §5, translation in px. Add delta **before line breaking**. M is visual only. |

[K] Insert before a span to shift it. Insert strictly inside the left pair unit to grow both length and seam by inserted bytes; inside the right unit grow only length. At the seam retain the pair only if the original units remain adjacent, updating their boundary. Edge insertions stay outside unless explicitly included. Trim/shift on deletion; remove pairs losing an endpoint or letters fully replaced. Isolate optional ligatures where possible; mandatory clusters move together. Revalidate against source units after edits. [Touch Type](https://helpx.adobe.com/illustrator/using/tool-techniques/touch-type-tool.html)

| F | Value | Absence / applicability |
|---|---|---|
| 1 kind | E point/box/path | mandatory |
| 2 size | XY positive width,height px | mandatory only on box |
| 3 curve | Raw Geo, one open/closed subpath with positive arc length | mandatory only on path |
| 4 start, 5 end | L, LA; directed, unwrapped px or fraction of complete curve | 0 px, auto; path only |
| 6 pathFlags | u8 reverse traversal=1, flip normal side=2 | 0; path only |
| 7 alignTo | E baseline/ascender/descender/center (midpoint of those metrics) | baseline; path only |
| 8 blockAlign | E start/center/end/justify across unused block space; justify one line = start | start; box only |
| 9 sizing | E fixed/auto-block | fixed; box only |

[K] Local (0,0) anchors the point baseline or physical box upper-left; path geometry is local. V17 places all three. First box baseline is ascent from block-start. Fixed boxes retain overset. Points wrap only at authored breaks.

| Auto-block mode | Inline wrap limit | Block-start held fixed |
|---|---|---|
| horizontal-tb | F2 width | Top; replace height. |
| vertical-rl | F2 height | Right; replace width and postmultiply V17 by local translation (oldWidth−newWidth,0). |
| vertical-lr | F2 height | Left; replace width. |

[K] F2's block dimension is the **last composed extent**. Ignore it as a wrap constraint. Measure occupied line bands/paragraph spaces on an unbounded block axis, minimum one insertion line for empty text. Publish F2, V17 and result together, including for sheared/rotated boxes.

[K] Path auto-end is the open endpoint or closed start + circumference. After resolving defaults, clip to the open curve; end before start is invalid, equal endpoints give zero capacity, closed paths show at most one lap. Reverse changes start/tangent; Flip Side changes only the side used for baseline placement and preserves the handedness of the glyph basis derived from the directed tangent. Rainbow places rigid clusters tangent at advance midpoints. P1 aligns about a point, within the path interval or within the box's inline measure. Start/end follow P3; left/right use physical sides horizontally, low/high inline stations vertically or on curves. Justify an unbounded line as start. [Path placement](../../../photocraft/docs/path-text-placement.md)

## 5. Composition

[K] In horizontal-tb, inline is +x, ascent is −y and descent is +y; in vertical-rl and vertical-lr, inline is +y, ascent is +x (CSS line-over) and descent is −x. Map transformed display text to S1, resolve shaping/bidi, apply pair/tracking/letter advance, break lines, reorder visually, place baselines, then apply letter M and path mapping. Store frame-local ink and hit geometry; paint with V17 once. Vertical writing uses vertical advances/origins and available vertical alternates with C15 orientation. Ligatures and length-changing case substitutions retain logical source offsets.

## 6. Saved result

[K] All R fields are mandatory, even empty tables. Coordinates are frame-local px except R6 em curves. **Ref** = Range base, Opt(U S7 ordinal,Range auxiliary). Base addresses S1; auxiliary addresses secondary text owned by the selected span. Auxiliary is invalid for either first-save span. This trailing option gives future annotation lines/clusters and their carets a distinct address space.

| R | Payload in order | Completeness |
|---|---|---|
| 1 slice | Range of consumed S1 including invisibles, starts at 0 for independent frames. Remainder is overset. | Same two boundaries address any future linked frame. |
| 2 stamp | E native/source-outlines/source-pixels,Str composer ID/version,Str shaper ID/version,Str Unicode version,Opt(Hash break/language data). Native supplies all; unknown foreign strings empty. | Identifies composition; further evidence can append to R. |
| 3 faces | List(Blob(D actual),List(Tag4,H effective axis),u8 synthesis as C13,E exact/catalog/name/substitute/script-fallback). Native D9 required, D8 selects face. | Program/instance/reason independent of font delivery, including future embedding. |
| 4 lines | List(Ref,XY baseline origin,XY inline unit tangent,Q ascent≥0,Q descent≥0), logical composition order. Tangent squared length within 10⁻⁶ of one. For a curved path line, write the directed unit tangent at its first cluster station, or (1,0) if the line is empty. | Directed baseline covers vertical lines; per-cluster stations describe curved lines. Ruby/split-area lines get separate rows; generated/empty lines can anchor at zero length. |
| 5 clusters | List(U line,Ref,Opt(U primary face),u8 bidi level 0..126,XY origin,XY advance,List(U offset,XY caret,E upstream/downstream)). Rows/stops in visual order within line/cluster. Offsets absolute in Ref's selected string. | Ligatures, zero-ink spaces, auxiliary readings, generated insertion anchors and both bidi affinities fit. |
| 6 outlines | List(E nonzero/evenodd,List(H x,H y,List(segment))). Each contour starts x,y and closes implicitly. ≥1 contour and segment per contour. Segment = E line/cubic + one/three H pairs (controls then end). | Final em curves include glyphs, decorations and baked deformation. |
| 7 instances | List(U outline,Opt(U face,U gid≤65535),Opt(U cluster),M em-to-frame). | Curve, provenance, source and placement vary independently. A warp can supply evaluated curves. |
| 8 draws | List(E opcode,Blob operands), back-to-front. Shape=0: List(U instance),Blob(paints). Image=1: U V19 key to capy.image/1,M image-pixels-to-frame,E nearest/linear,Opt(U cluster),Opt(U face,U gid≤65535). | Final shapes/images cover color glyphs; length-framed new opcodes can append. |

[K] R4 line bases lie in R1, cluster bases in their line, caret offsets in their selected range. Auxiliary/base lines may overlap. Generated ink anchors at an insertion boundary; unknown foreign maps may be empty. Native font-backed clusters reference their actual primary face, including whitespace. GIDs are optional provenance. Preserve image color/alpha.

[K] Divide font coordinates by unitsPerEm, flip y once and round to H nearest-even. Quadratic p0,q,p1 → cubic controls p0+⅔(q−p0), p1+⅔(q−p1). Baked shapes may use 1 local px/em. Intern outlines by first instance use, number instances by first draw use, faces by cluster then instance then image use. Each R8 shape fills/strokes the **coverage union of its transformed instances, each with its own R6 fill rule**. Keep separate draws for intentional overlaps.

[K] Text, metrics, span, writing or frame edits update affected layout/ink; paint-only edits retain valid maps/curves. V17-only placement reuses R. Capture changed bindings and fallback atomically. Zoom, opening, new engine versions or font availability never trigger reflow.

[K] Earlier evidence gives ~44 kB/89 distinct f32 outlines. For **1,000 Japanese glyphs**, 400 unique × 500 B + instances × ~57 B and two-caret clusters × ~79 B (1,000 each) + ~16 kB overhead ≈352 kB decoded, or ~652 kB for 1,000 unique. Target 1 MiB monochrome; dense 2048² RGBA8 fallback adds 16 MiB before compression. Qualify actual packed sizes, complex faces and color pages. Size evidence: `artifacts/text-research/text-model-astra.md`.

## 7. Paint and outlines

[K] C3 paints each run in listed order. V3 applies to the whole silhouette. A Stroke before CharacterContents strokes the union once, including holes and overlapping letters. CharacterContents then paints styled glyphs and decorations. For bitmap/color glyphs **bake the outline during composition** into an image or traced-shape draw. R8 already includes the complete Text appearance. A sibling Path can paint the frame background. Outer opacity, masks and FX apply afterward.

[K] Type to Outlines uses R paths/paints even without fonts. Bake V17 into native 1/256-px paths at the same stack position; preserve winding, order, decorations and outer effects. Check quantization. Pixel-only/mixed art requires explicit mixed/flattened conversion or retention of the original. Undo restores the leaf.

## 8. Read, write and copy

| Condition | Outcome |
|---|---|
| Missing font or different engine | Paint saved R. Placement works. Identify substitution/appearance loss before an explicit metric edit; retain the request. |
| Unknown required kind/tag/span/frame/paint/opcode, unsupported asset or bound | Lock the entire vector object using its fallback. Preserve all streams, slots and fallback through save/session/worker. Without usable fallback the artwork is unsupported. |
| Unknown ignorable outer item/property | Existing flag/class rules govern retention and cross-object transfer. Unknown parent is atomic. |
| Encoding/structural fault | Invalid; fallback cannot repair corrupt bytes. |
| Copy/merge | Allocate new local IDs. Rebind slots by resolved target identity, preserving media keys or remapping S/R together. Separate copies can share immutable data without linked editing. Opaque objects travel whole with their closure. |

[K] **Shipping requires amending the package's vector-records section.** Today a capable reader drops the fallback on save. A capable writer must keep a valid fallback for every object using post-revision-1 vocabulary, regenerate it when stale, and drop it only for pure revision-1 objects. Capture all local siblings, excluding outer occurrence effects. An opaque reader preserves the original. [Current fallback rule](../reference/capy-package.md#vector-records)

[K] Replay a V20 object block only after matching its decoded story, styles, placement, dependencies, source indices and appearance to the export target. Shared Txt2 requires matching the whole inventory; a whole-file capsule requires an unchanged document. Otherwise regenerate qualified fields or export captured ink and retain originals.

## 9. Interchange

[K] E = qualified editable mapping, O = outlines, I = pixels, P = original bytes. Report losses on export; P alone supplies no visible ink. Attribute matrix: `artifacts/text-research/due-diligence-neon.md`.

| Source [S] | Import and return path [K] |
|---|---|
| Photoshop PSD/PSB | E TySh matrix composed with PointBase → V17, BoxBounds → F2; UTF-16 Editor.Text and RunLengthArray → S1/5/6 with verified terminal CR removed. FontSet, size, FillFirst/StrokeFlag, tracking, leading, caps, synthesis, language → D/C; indents/alignment → P. Convert points using source ppi/72 and thousandths-em by /1000. Explicit calt=0 preserves Photoshop's off state. Kerning at j applies after j−1; AutoKerning=false may mark j−2 manual. Match Txt2 by TextIndex **and** story for mode/path. Rebuild affected global and layer blocks on export. Warp/cache/custom composer → I/P. Keep base Fill opacity separate from layer FX/opacity. [EngineData](../../../photocraft/crates/text/src/psd/import.rs) · [Writer](../../../photocraft/crates/text/src/psd/build.rs) |
| Illustrator | E point/rectangular area/path, path handles/flip/metric alignment → F, Touch Type → S7.1, run vs whole-text paints → C3/V3. Translate source pivot to the cluster baseline. Skew, 3D ribbon, stair-step, gravity, path spacing and stretch → O/P. Threads, columns, arbitrary area and envelopes → O/I/P today. Retain private AI bytes only while equivalent. [Frame types](https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/) |
| SVG / Inkscape | E text/tspan → S1/5; simple x/y → V17, text-anchor → P1, textPath → owned F3–7, inline-size → F2/9. Write text with owned path in defs. Pen lists, textLength/lengthAdjust, viewport-dependent positioning → O/P. For unicode-bidi use equivalent Unicode controls in S1 and P3, otherwise O/P. Preserve legacy flowRoot/shape flow and fallback tspans once, without inventing paragraph breaks. [SVG text](https://www.w3.org/TR/SVG2/text.html) · [Inkscape flow](https://wiki.inkscape.org/wiki/Release_notes/1.0/en) |
| Krita | E SVG text/runs, basic vertical layout and fixed inline measure. Resolve CSS/Krita em against the source element's computed font size, rem against its root; store C2 and paragraph/frame lengths in px. Ordered shape-inside/subtract with padding/margin → O/I/P today. OT ruby glyph form → C16; a reading carries extra source structure. [Krita text](https://docs.krita.org/en/reference_manual/tools/text.html) |
| Clip Studio | E decoded runs, upright/mixed orientation, ordinary circle path, solid text edge. Ruby, TCY and attached balloons → O/I/P today. Preserve actual layer visibility on PSD import: image only, image + hidden Text or separate text and balloon pixels. [Celsys readings](https://help.clip-studio.com/en-us/manual_en/480_text/Vertical_text_and_readings.htm) · [PSD export](https://tips.clip-studio.com/en-us/articles/6549) |
| GIMP XCF | E parasite/markup → S/C/P, dynamic → point, fixed → box where overflow matches. Convert units using file resolution. Painted flag 0x2 → authoritative I+P; never overwrite touched pixels on open. Centered outline → Stroke; inner/outer, pattern, dash or additive line spacing without exact mapping → O/I/P. Export editable XCF only with regenerated parasite **and** layer pixels. [XCF](https://developer.gimp.org/core/standards/xcf/) · [Text options](https://docs.gimp.org/3.2/en/gimp-tool-text.html) |
| Affinity | E artistic/frame/path → F/V17; family, axes, tracking, leading and caps → D/C. U+2029 → LF, U+2028 remains a hard break. Frame fill → sibling Path. Independent underline/strike colors/styles/offsets, highlight, wrap rules, mesh and unqualified FX → O/I/P. Affinity PSD text export rasterizes text (I); SVG can retain text or export curves, PDF can retain positioned glyphs/subsets or curves. Neither implies a recoverable thread. Affinity evidence: `artifacts/text-research/due-diligence-neon.md`. · [Export settings](https://www.affinity.studio/help/sharing-export-settings/) |

[K] Warichu, links, inline objects, source whitespace modes, dominant baseline, per-line decoration styling, indent flags, lists and justification triplets get O/I/P when their semantics matter. A source's inline image can appear in captured ink; it has no editable inline story field. Preserve unsupported rasterization, hinting and DTP controls with their authoritative appearance.

## 10. Byte walkthroughs

[K] Hex fragments are decoded payload bytes. q(n) is the eight little-endian Q bytes, p(n)=00 q(n), e(n)=01 q(n); Id=q(1) q(0) q(0) q(1) q(0) q(0). Each fragment supplies the identified field or row.

| Case | Bytes and expected behavior |
|---|---|
| Point leaf | `50 01 0e e8 03 01 00 88 04 01 01 c0 04 03 20 01 00` places item 1 with story/result at slots 0/1. An older vector reader uses the entire object's fallback. |
| Touch Type | In `66 66 69` (ffi), row `01 01 01 30` + q(0) q(1) q(−1) q(0) q(0) q(0) turns the middle f 90° after splitting optional ligation. |
| Advance vs visual M | For 日本 with 10 px advances and a 20 px wrap limit, row `01 00 03 39` + Id + p(4) makes 14+10 overflow, moving 本 to the next line. With `01 00 03 30` + q(2) q(0) q(0) q(1) q(0) q(0), both fit; only 日's ink widens. |
| Combining mark in a pair | For `61 cc81 56`, row `00 00 04 01 03` disables kern at byte 3. Insert `cc80` before the existing accent. Row becomes `00 00 06 01 05`; V retains its partner. |
| Closed path seam | On a 100 px loop F4=`80 01 09` p(80), F5=`a0 01 0a 01` p(120). Visible interval 40 px, including 20 past the seam. F6=`c0 01 01 02` flips side only. |
| Vertical auto-block | S8=`80 02 01 01`, F9=`a0 02 01 01`, F2=`40 10` q(40) q(100). Growing to width 64 keeps wrap height 100; with initial translation (100,0), new tx=76, right edge=140. S8 value 02 instead pins the left edge at 100. |
| Units and explicit auto | C2=`40 08` q(20), C5=`a0 01 09` e(0.1) means 2 px tracking. C7=`e0 01 0a 01` p(24) remains explicit even when auto also yields 24 px. |
| Canonical resave | For AB, S5=`a0 01 05 02 01 00 01 00` is valid. Canonical S5=`a0 01 03 01 02 00`; both source bytes retain C index 0. |
| Missing face | D9=`a0 02 20` + 32 digest bytes. On explicit substitution R3 reason byte 03 accompanies the actual digest. Opening paints original R8 and preserves D9. |
| Bitmap ink and paste | R8=`80 02 37 01 01 34 00` + Id + `00 00 00` draws media key 0, nearest, no cluster/face. V19=`e8 04 01 03` may become `e8 04 01 07` on paste. The same result bytes still paint the image, including its baked outline. |
| Unknown span | S7=`e0 01 05 01 7f 00 01 00` is a framed unknown kind on [0,1): lock the object. Dropping the final length byte makes it truncated and invalid. |
| Painted XCF | S1=`20 03 41 c3 a9` (Aé), S5=`a0 01 05 02 01 00 02 01`. Two UTF-8 runs coexist with stamp provenance byte 02 and saved modified pixels. |

## 11. Qualification

[K] The **first release's composer lays out every normative feature**, including both vertical directions, valued OT features/axes, and per-letter affines/advances. UI controls may arrive later. Before enabling text saves, qualify actual PSD, SVG, Inkscape and Clip Studio files with known source rendering, fonts and edits. Verify source ranges and carets, selective reflow, visual matches on font-missing reopen, cross-object paste, old-reader fallback resave and return to the source app. Include KRA, XCF, AI and Affinity files for claims about their formats. Unverified mappings stay O/I/P. Review approval and file qualification are separate.

## 12. Complexity budget

[K] Two new kinds, six new outer tags plus four existing tags (V3–V6) on Text, three resource types, two span kinds and **61 local fields** (8 story, 10 font, 18 character, 8 paragraph, 9 frame, 8 result). Each outline lives in its frame's result. Keeping S separate allows future frames at different depths to share one source without duplicating runs or pointing at an owner-frame. No glyph resource, flow manifest or group is needed for first save.

[K] Reuse PhotoCraft's verified PSD unit/index conversions and arc-length mapping. Its layer summaries, mutable CPU caches, point-based native units and silent run repair would duplicate state or lose authored distinctions. Keep portable typed values, source maps and frozen ink. PhotoCraft audit: `artifacts/text-research/due-diligence-neon.md`.

## Appendix. Extension sketches (non-normative)

[K] Each entry describes an append point. Assign identifiers, bytes and defaults only when that feature ships. Existing stories, frames and results keep their meaning.

| Later feature | How it can append |
|---|---|
| Shape text and wrap | Append a frame kind with ordered inside contours, holes, subtract contours, inward padding and outward obstacle margins; add optional columns/gutters, first-baseline options and insets. Live bindings use typed references and retain owned contours when detached. Existing boxes and paths keep their geometry. |
| Linked frames | Add explicit membership and rank for frames sharing a story. Compare resolved **portable target IDs** for story, story-media prefix and style library across objects. Count only placed occurrences in one composition; two placements of a threaded object there are ambiguous until detached. Saved slices preserve order and overset independently of paint depth. |
| Groups and balloons | Append a Group and typed roles. For joined bodies and pointed/rounded/bridge tails, body contours and tail spines are the single editable geometry; suppress ordinary operand draws and paint their union once from the lead body's style. Thought circles remain editable paths painted separately. Captions may bind to the visible body union, excluding tails, and reflow with padding on resize. |
| Warp and envelopes | Append an optional warp property to Text. Keep the undistorted story and bake its evaluated ink in the existing result. Consider Cylinder separately from the fifteen bend presets; mesh/envelope support is deferred, with O/P until qualified. [PhotoCraft Cylinder](../../../photocraft/crates/geom/src/warp.rs) |
| Ruby and vertical composition | Append non-coalescing ruby and TCY span kinds. Base/reading partitions can express mono, group and jukugo; use the existing secondary-source operand in result lines/clusters. Keep adjacent explicit TCY units separate. CSP punctuation pairs such as !? or !! can materialize as individual TCY units, separate from an automatic digit policy. Additional vertical break/annotation rules can append to spans or styles. |
| Paragraph and character options | Append word spacing to C and tabs/hyphenation to P. Sketch tabs with explicit stops plus a default interval (auto eight space advances or a resolved positive px interval). Paragraph and frame lengths remain in px. |
| Named styles | Append a library binding and definition/override properties. Preserve stable definition identity and explicit local overrides equal to inherited values. Existing effective C/P rows remain readable in their own right. |
| Font programs | Append an opt-in document-private binding through media and a descriptor field distinguishing original vs embedded/subset digest and face. Honor licensing/subsetting restrictions; keep fonts private to the drawing. [OpenType rights](https://learn.microsoft.com/en-us/typography/opentype/spec/os2#fstype) |
| Phase 2 Paint and color glyphs | Add paints/dashes/aligned strokes to shared vector paint. For inner/outer, clip to the coverage union; disallow asymmetric width profiles with noncenter alignment until their combination is specified. Item-bounds gradients use the pre-V17 local ink bounding box. More color glyph paints can append draw opcodes; existing images remain exact. |
| Affinity interchange | Native and SVG may expose editable text; Affinity PSD text export delivers pixels. Preserve provenance and qualify each exporter version. |

DONE
