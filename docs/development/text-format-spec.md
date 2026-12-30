# Text in a Capy drawing

[Developer guide](README.md)

One **Text** item places one frame of one story in a vector object. A layer may contain other items too.
The **story** (S) and **frame** (F) are the editable source. The **result** (R) freezes their complete
flat appearance, including color glyphs, with a separate silhouette for later fills and outlines.
**Steps** (V3) operate on that result or on a group. Apply placement after steps.

Always open on R, including when the original fonts and composer are available. Loading, zooming,
moving the intact assembly, exporting, installing fonts and changing software versions never
trigger reflow or rewrite source bytes. The same rules apply to saved files, recovery,
history snapshots and worker transfers.

| Need | Sections |
| --- | --- |
| Decode | [Outcomes](#1-what-a-reader-can-do) · [Bytes](#2-byte-grammar) · [Registry](#3-vector-and-resource-registry) · [Limits](#4-admission-limits) |
| Edit | [Story and styles](#5-story-fonts-and-styles) · [Spans](#6-s7-spans) · [Frame](#7-frame-links-and-balloons) · [Composition](#8-composition) |
| Display | [Result](#9-saved-result) · [Steps](#10-paint-steps-and-groups) · [Fonts](#13-fonts) |
| Preserve | [Edits and transfer](#11-edits-splits-merges-and-transfer) · [Older readers](#12-older-readers-and-the-layer-picture) · [Interchange](#14-interchange-and-extension) |
| Verify | [Worked bytes](#15-worked-bytes) · [Release checks](#16-release-checks) |

## 1. What a reader can do

A fault inside S or F settles only its Text. A fault in R or the vector stream can lock
the whole object. Start with the [package](../reference/capy-package.md).
These outcomes govern **every** read, including transfer, recovery and history.

- **Invalid** marks a format violation. Inside a vector object with a usable fallback it
  acts as **Picture**. Without one it fails the load. Faults of the package itself (01)
  always fail the load and are the one named exception to opening every drawing an earlier
  release opened.
- **Picture** keeps the entire vector object and displays its locked fallback (§12). Without a
  usable fallback preserve the unsupported artwork. Never skip a draw or show a partial title.
- **Settle** keeps this Text's S, F and R as immutable bytes. Play R and the applicable steps.
  Freeze its source and bindings as specified under Preservation. Other items can remain editable.
- **Ignore** has no effect on playback or editability. Retain the bytes with their unchanged
  owner. **Use** accepts the value. **Write** is an authoring requirement only.

### Order of checks

1. Package checks, including slot target admission (16), apply independently of object decoding.
   Within an object, check framing, limits and references in reading order (§§2–4), including
   hidden ink, zero-opacity groups, unused rows and forward references. Never enter an opaque
   payload or continue beyond an admission bound. Stop decoding that object at the first
   **Invalid** or **Picture**. A later fault cannot change that outcome.
2. Check each Text separately even when it shares S or R. **Every** fault inside S or F
   settles that Text, including framing, limits and private addresses, whatever outcome
   the row gives. V18's own property header and extent belong to the outer vector stream.
3. **Settle** and **Ignore** never end object decoding. Check R's own framing, indices and
   ink bindings independently of editability. An unknown layout or address domain disables
   only tests that require it. An opaque parent hides its children's semantics. Use generic
   vector framing there (§11).
4. For texts still eligible for editing, check private S and F addresses, including those
   used by R (†), and combinations requiring readable source. A single **Settle** finding
   settles the entire Text. Finally collect growth claims from the remaining texts and
   settle all claimants in each conflict simultaneously. A settled Text claims no growth.

### Reader checks

This is the outcome table. Read each row at its stated scope. “Framing” includes the primitive
encodings of a known layout. The interiors of ignorable hints and recipes have their own
rows. The general rules cover all fields, including components of tuples and nested paints.
The more specific scope controls. In particular the vector envelope of a misplaced K or V
still has framing, but its meaning on that owner is unknown. Use 18 without decoding its Data
as if it were on the usual owner. The field tables give the bounds and defaults
used below. Every other valid combination has outcome **Use**.

| ID | Scope and condition | Outcome |
| --- | --- | --- |
| 01 | Package framing, identity, integrity or reference failure, including a missing package target, cyclic package ownership, broken required fallback, CRC failure, malformed required descriptor or known compression, wrong decoded size or unconsumed input | Invalid at package level (the one named exception to opening every drawing an earlier release opened) |
| 02 | Understood U or Z nonminimal, too long, overflowing or truncated. Missing Byte, E, B, Q, H, Tag4, Hash, selected tuple member or present Opt value. B outside 0,1. Nonfinite Q or H. Ill-formed declared UTF-8 | Invalid |
| 03 | Length outside container, count impossible even at minimum row width, count disagrees with complete rows, trailing bytes in known layout, missing or surplus End, record split across chunks | Invalid |
| 04 | Local Set number zero, repeated or decreasing Set or vector property number, changed flags on a known Set number, even R11, or on K1–K4 and V1–V14 outside opaque payloads. Check numbers independent of flags | Invalid. Any other K or V number with changed flags is unknown and follows those flags (11, 12), as in released readers |
| 05 | Negative zero at any understood float, including V23, Hf, geometry, color and hints | Use as +0 before range checks. Write +0 in new encodings. Keep reused bytes intact |
| 06 | An extent, count, depth or work requirement exceeds §4 within an object. Check that declared extents and minimum row costs fit first. See 22 for V5 | Settle for S or inside F. Picture for the outer vector stream or R. A vector chunk over 64 MiB is a package limit and uses 07. For an interior V14 or R11 limit use 23 or 64 respectively |
| 07 | Drawing-wide resource admission exceeded, a vector chunk over 64 MiB, or package semantics unsupported outside an object | Preserve unsupported artwork under the package contract |
| 08 | Unrecognized field, span, variant, enum, mask bit, unit or semantic constraint in S or F, even if marked ignorable. Includes D, C, P and S paints | Settle |
| 09 | Unrecognized top-level R field with flags exactly 1, or ignorable vector extension in an R paint | Ignore. Keep its bytes with R |
| 10 | Other new R field, or unsupported metadata independent of playback, including D in R3 | Settle |
| 11 | Unrecognized required ink, silhouette, placement, step, paint, outer record or property, reserved outer bit, unknown R2 mode or independent playback impossible | Picture. Inside S paints use 08 |
| 12 | Unrecognized ignorable outer record or property without reserved bits, including a whole opaque parent. Unknown anchor kind in outer Geo | Ignore the extension under §11. Use an unfamiliar anchor as a corner on edit. In F use 08 |
| 13 | Explicit default, absent optional field, unused or equal internable row, mergeable runs, repeated references, unsorted unique axis or feature tags, unavailable font or composer | Use. Apply absence and edit rules, never normalize on load |
| 14 | Record count outside 1…64 in a main chunk, false chunk count, duplicate item identity, zero main item ID where required, zero Items entry, slot index outside object or invalid next_item | Invalid |
| 15 | Present V15, V16 or V19 entry out of slots, or V22 ID absent from the object's item stream. Check even unused entries | Invalid |
| 16 | V15 or V16 absent or with other than one well-framed slot, V18 absent, existing V15 or V16 binding of wrong type, unsupported required resource encoding | Picture. Keep unused opaque slots. Independently, preserve the whole artwork for any slot naming an object other than `capy.image/1` or a resource with outgoing references, even if unused |
| 17 | Unused V22 entry names an existing item of any kind. Multiple V19 or V22 entries name the same target | Use |
| 18 | Known K or V on wrong owner or in wrong stream, including V25 on Text, K6/K7 in ordinary paints, V12 outside a Path stroke or wrong K6 multiplicity | Picture in the object or R. Settle in S |
| 19 | Vector content violation on the proper outer owner. Missing V1, V7 or V13, V7 with no record or trailing bytes, empty V1 or subpath, invalid V4, V11 below 1, V12 empty, conflicting t flags, bad t, negative factor, unordered or off-path knot, V13 alpha outside [0,1] | Invalid under §3. Misplacement uses 18. Inside local Paints use 66 for semantic failures |
| 20 | K11 in the main stream repeated, late, nonanonymous, without fallback or without exactly one 48-byte V23. Exactly singular J | Invalid in the vector stream. A required fallback with exactly singular Hf is broken (01) |
| 21 | Unsupported precision or range in a required vector value, including Geo precision, V8 ≥ 2³¹, knot segment beyond U32, unsupported subpath or knot flags, unknown cap, join, color coding or rule, unusable J, Hf or W | Picture. Settle if confined to S or F |
| 22 | Unreadable V5 or V6, including an overlong name. Unreadable, unknown or stale V14 other than a balloon | Ignore as in the package |
| 23 | V14 balloon interior malformed, unknown, stale or beyond limits. Includes keys, next key, missing bodies, body or tail parameters, centerline, link, dimensions, scale or fingerprint | Ignore the recipe, keep V1. Settle dependent texts under §7 |
| 24 | V17, V21 affine or V27 requires inversion but has no usable inverse. V25 open. V26 outside [0,1]. V21 or V27 missing. Nonzero ID on anonymous K2–K4, K6, K7 or K9 | Picture. Settle inside S. For a nonzero ID on K2–K4 in a Path's own V3, use the paint and write ID 0 when rebuilding that record |
| 25 | Gradient kind, box for this owner, spread, color (including stop alpha outside [0,1]) or interpolation unsupported. Coincident endpoints or circles, negative radii, too few, decreasing or out-of-range stops | Picture in R or object. Settle in S. Equal offsets in order are legal |
| 26 | K7 style or amount outside §10, nonzero amount with style 0, bad rectangle, fewer than two breaks in either direction, invalid grid breaks, or a complete control list of the wrong dimensions | Picture. A count that cannot fit its bytes uses 03 |
| 27 | Perspective wrong corner order, nonconvex or degenerate, or mapping exceeds finite playback support | Picture. Refuse that new edit. Content past the horizon is clipped (§10) |
| 28 | Finite bend or grid folds, crosses itself, reverses orientation, flattens an edge or has coincident controls, even at an extreme amount | Use §10 |
| 29 | Missing required S, D, C, P, span or F attribute, including one required by a known variant. Empty table where a minimum is specified. Wrong field for the selected kind | Settle. A present but truncated tuple uses 02 |
| 30 | † A D, C or P table index in C1, C23, S5, S6, a replacement or reading is outside the addressed list. A media or operand index in S or F is outside V19 or V22 | Settle |
| 31 | † S5 cumulative length, S7 range, pair seam or reading partition runs beyond its addressed string or span, overflows or splits a UTF-8 scalar | Settle |
| 32 | † Zero or duplicate S7 mark identity, duplicate C16 feature, C17 axis or C23 axis or feature key within one list | Settle |
| 33 | S5 zero-length run or short partition, wrong S6 count, S9 zero or not above live marks | Settle |
| 34 | D1 empty list or D1–D4 empty name or version, D5–D7 out of range, D10 outside catalog syntax, invalid Tag4 repertoire, C16 or C23 feature value above U32 | Settle. A printable but unfamiliar tag is ordinary data |
| 35 | C2, C7, C9, C10 or C23 ratios nonpositive, C4 or C23 language syntax or C20 own string outside the stated limits, P7 or P16 negative, P8 nonpositive, P12 above 4 | Settle |
| 36 | S7 empty span, rows out of start-ascending or end-descending order, repeated pair seam or pen start, pair seam at an endpoint, or hard break in a pair, upright group, fit or reading base | Settle |
| 37 | Crossing treatments, another treatment inside each-letter even at equal range, or fields 5 or 9 present on each-letter. Opacity outside [0,1] | Settle |
| 38 | Replacement lacks D9 for a numeric gid, gid exceeds 16,777,215, drawing has an empty outline or contour, unknown segment or negative advance | Settle. Actual glyph membership is an edit check |
| 39 | Pen spans other than one scalar, crossing fits, negative fit length, overlapping upright groups or overlapping readings, empty base pair or short partition | Settle. Different kinds may overlap as in §6 |
| 40 | Grapheme, script, join, shaping-unit, replacement-letter, break, lane and generated-ink choices, including the one-grapheme rule for new emphasis | Write. Never resegment to admit a drawing |
| 41 | F1 applicability or required field violation, F2 nonpositive side, disallowed L unit anywhere in source | Settle |
| 42 | Explicit F5 before F4 in the same allowed unit, using the F4 absence default | Settle. Equality or an empty interval after resolving other units or auto is legal |
| 43 | Empty region, required operand list, owned Geo or subpath, open owned outline, unusable operand M, negative padding or exclusion distance | Settle |
| 44 | Existing V22 target used as a path has another kind. Body selector names a tail or missing key, or required balloon recipe is gone or unusable. Link cannot be resolved in a common plane | Settle |
| 45 | F12 nonpositive or reversed bounds, wrong ratios or frame for mode, auto-block with nonfixed fit, grow without an eligible target, inconsistent body scale or competing growth owners | Settle all conflicting users. A repeated use by one owner is legal |
| 46 | Missing R1, R3, R4, R5 or R10, or a required attribute of an R3 descriptor | Settle. Missing R2 or R6–R9 uses 56 |
| 47 | † R1, R4, R5 or a caret overflows or crosses a scalar boundary, or is outside the addressed S1 or reading string. Mark ID absent. Area region index outside F10 | Settle |
| 48 | R1 starts elsewhere than 0 within S1, R4 outside R1, auxiliary owner has no secondary string, base outside mark, pair correspondence wrong, or otherwise valid subrange or stop outside its parent interval | Settle |
| 49 | Native R2 empty composer, R3 descriptor or axes outside §5 bounds or syntax, synthesis or reason unknown, R7/R8 provenance gid above 16,777,215 | Settle. D9 absence, no provenance or unavailable optional metadata is legal |
| 50 | Duplicate axis key in one R3 list, any index into R3–R7 outside its known table, or R8 image or R paint media key outside V19 | Invalid even on settled or foreign text |
| 51 | R4 tangent or metrics outside §9 bounds, rows start above zero, decrease or skip a number, one row spans regions, valid regions go backwards or a non-area region is nonzero | Settle |
| 52 | R5 fragment indices decrease, fragment and cluster address different strings or marks, level above 126, unknown affinity, or a valid nonempty native R1 with no base fragment or no base cluster | Settle |
| 53 | R10 nonpositive, inconsistent with fixed mode or outside the applicable F12 interval | Settle |
| 54 | Actual provenance, exact map coverage, caret completeness and visual order, correspondence to real letters, layout or shaping, deduplication, first-use order, choice of fit and which ink belongs in R9 | Write. Do not guess missing ink by comparing tables |
| 55 | R6 or R7 rows unused, finite singular R7 or image placement, repeated or forward image references, empty R8 list, shape, paints, group or R9 list | Use. A collapsed image has no area |
| 56 | Missing R2 or any of R6–R9, unsupported R6 rule or curve, empty outline or contour, required R8 paint or draw unsupported, image binding resolves to a non-image, unknown sampling, or group opacity outside [0,1] | Picture |
| 57 | R8 shape or R9 image ordinal outside the complete R8 tree | Invalid. If an unknown subtree hides the numbering, use 59 |
| 58 | Shape or silhouette names an existing non-image draw as an image, including itself, or uses an unknown reference kind | Picture |
| 59 | Unknown draw layout, child structure, or required mapping or coverage semantics prevent faithful playback | Picture. Do not validate shifted ordinals against a partial tree |
| 60 | Ink-independent unknown R2 metadata, map, annotation or glyph provenance with preserved placement and silhouette | Settle. An extension requiring a different draw layout uses 59 |
| 61 | Inside R11, no matching R3 key, unusable face or axis key, unknown class, invalid x-height, duplicate or malformed script, including wrong case | Ignore that row |
| 62 | Duplicate R11 face key | Ignore every hint for that key |
| 63 | R11 rows, unique axes or valid script tags out of writer order. Unknown but syntactically valid script | Use |
| 64 | R11 row framing lost, malformed U or B, count cannot fit, unconsumed bytes or interior limit exceeded | Ignore the whole field. Its outer Set header and extent still use 03–04 |
| 65 | Successfully decoded unanchored object, with or without fallback. Anchored fallback marked nearest | Use I for unanchored W and ignore its fallback only on successful decode. Keep nearest stale under §12. Write the required pair on save |
| 66 | Items class in a required local paint value, missing local V7 or V13, local V11 below 1 or V13 alpha outside [0,1]. Empty V25 or subpath | Picture in R or object. Settle in S |
| 67 | Empty F3 subpath or no nonconstant segment. Zero or multiple subpaths | Settle. Same defect inside a recipe uses 23 |
| 68 | Supported R2 mode 2 with leaf steps, R2 mode 0 or 1 with no ink, empty R1, omitted foreign map contents or a space with no instance | Use §9. All serialized steps still require validation |
| 69 | Removing a target of an opaque or unused binding on edit, unsupported conversion or copy that would strand dependencies | Write. Keep settled bindings as below. Elsewhere rebind safely or refuse before publication |
| 70 | Authoring, composition, edit, import, copy, export, capture and canonical encoding instructions without a read test above | Write. Refuse an unrepresentable edit before commit |

### Preservation

A future top-level R attribute must leave existing playback complete. An operation requiring
a backdrop, other artwork or a replacement for that playback needs a new required outer tag.
A locked picture moves, duplicates or transfers only with the **whole** preserved object.
A playable settled Text can move, stretch, hide, reorder, duplicate, change active whole-item steps
or convert to paths under §§9–13. While it stays settled, keep V15, V16, V18, V19, V22
and the targets of all named slots unchanged, even for repeated or unused entries.
On copy or transfer remap only outer bindings in place (§11). Keep **every** V22 target
in the object, with every body key of its balloon recipe. A target may otherwise move or change
independently under the edit rules (§§7, 11).
Move the assembly together when requested. A missing font alone never makes source opaque.
Follow dependencies by identity once per item. A cycle of unused entries does not make
an ownership cycle.

## 2. Byte grammar

Numbers following a letter are field numbers in that set. K numbers identify vector kinds and V
numbers identify vector properties. S7.5 means span kind 5, with its own field numbers. Numbers,
assignments, units, defaults, flags and limits are permanent. Do not infer them from enum order in code.

| Symbol | Exact representation |
| --- | --- |
| U | Minimal unsigned LEB128, 0 through 2⁶⁴−1. At most ten bytes, at most one data bit in byte ten. |
| Z | Signed 64-bit integer as U, mapping n ≥ 0 to 2n and n < 0 to −2n−1. |
| Byte, B, E | One octet 0…255, one octet 0 false or 1 true, one octet enumerated in listed order from 0 unless numbered explicitly. |
| Q, H | IEEE 754 binary64 and binary32 respectively, little endian, finite. Read either sign of zero as +0. Emit +0 on encoding. Round to nearest with ties to even. |
| XY, Rect | Two Q in x,y order. Rect is four Q left, top, width, height with width and height positive. |
| M | Six Q xx,yx,xy,yy,tx,ty. Map to (xx·x + xy·y + tx, yx·x + yy·y + ty). A × B applies B first. Identity I is (1,0,0,1,0,0). |
| Raw, Blob, Str | Raw occupies the rest of its bounded value. Blob is U byte length and that many bytes. Str is Blob of strict UTF-8. Raw text has no inner length. No terminator or padding. |
| Tag4, Hash | Four ASCII bytes each 0x20…0x7e, case and spaces significant. Hash is the 32 raw bytes of SHA-256. |
| List(T), Opt(T) | U row count followed by exactly that many T, or B followed by one T only when true, respectively. A tuple concatenates its components in the stated order. |
| Range | U start, U length, half-open UTF-8 **byte** interval. Both ends must be scalar boundaries of the addressed string. Zero length denotes a boundary where allowed. |
| Set | Concatenate attributes to the enclosing limit, without count or end marker. Each is U((number << 5) OR flags), Blob(value). Positive numbers strictly increase by number, even for unknowns. Positional Set uses Blob(Set) exactly once. |
| L | E px/em/fraction then Q. F4 and F5 allow px or fraction (1 = full path length). All other L allow px or em. The Q is present for every unit code. |
| Geo, Rule | Self-delimiting [vector geometry](../reference/capy-package.md#vector-records), in 1/256 px, then, where listed separately, E nonzero/even-odd. Closed Geo requires every subpath closed. |
| Paints | Concatenated vector Fill and Stroke records to the end of the value, in painting order. Write anonymous records. See 24 for Path reads. Blob(Paints) adds one length. Color, width and stroke attributes use the package encodings. |

**Presence.** Write a required attribute exactly once, even for an empty value where allowed.
Optional Set fields use absence alone. C7, F5 and S7.5 field 3 have no presence byte.
A present tuple includes every member, with B only where the grammar says B or Opt.
There are no implicit trailing defaults. A missing **attribute** can leave a complete Set.
Missing bytes **in** a known tuple break its framing. A List can have zero rows unless a
minimum is stated. Its count describes the bytes present, independent of any semantic minimum.
For example a missing V18 uses 16, an empty V18 lacks F1 and uses 29, and a zero-byte
F1 lacks its E and settles the Text under 02. In local Paints an absent mandatory paint uses
66. A present record or value requires its declared framing, including exact consumption.

**Numbers.** Indices and ordinals are zero-based U including 0. Keys and identities are
positive U except where specified. Q and H have their full finite range unless narrowed.
M can collapse unless marked invertible. Compare the exact products of the stored linear
coefficients to test singularity. Never use a tolerance or a rounded or overflowing determinant
to declare a file corrupt. All new encodings, including K11 and V13, write positive zero.
Equality and ordering treat both zeros alike. Byte retention always wins over re-encoding.

Coordinates are px, x right and y down. Angles are clockwise radians and ratios dimensionless.
Em uses the effective size of the affected letter unless specified. Lengths and offsets permit
either sign unless constrained. Zero is literal, including zero opacity, length and position.

**Extensions.** Local flags are 0 except R11 (1, ignorable). Only top-level R admits flag 1
alone for ignorable extensions. All other unknown local flags require understanding. Local flags
never introduce an outer class or an external reference. Set numbers and their flags are permanent.
Extend a Set by adding numbers. Keep the entire header and extent of even an empty unknown.

If an unknown variant keeps fixed operands, check that framing. If its tail layout is unknown,
stop at the smallest enclosing length boundary. Never scan for another tag or infer the next
row's width. A new variant can change only the part inside its own length boundary.
A new D7 slant can hide the rest of D7, a new replacement the rest of S7.1
field 9, and a new F10 operand the rest of F10. All span kinds keep the S7 row header
and the framing of the enclosed Set. An unknown R8 opcode has its own Blob. Its subtree
can hide ordinals. Stop at Picture (59). A new CoverageRef kind always has a U.
A minimum cost uses only unconditional components. Charge at least five bytes per S7 row
and two per Draw or CoverageRef. Charge only the variant byte for an unrecognized
Operand or Segment with an unknown tail. A longer current alternative gives no higher
minimum for future alternatives.

**What survives settlement.** Keep one immutable byte extent each for S, F and R.
Check V15, V16, V19, V22 and their actual outer targets in every binding.
Charge opaque extents by their bytes and visible counts.
Once settled, stop interpreting S and F. Never require their internal table indices, mark
membership, string offsets or layout to agree with R. Metadata tests that need these domains
also stop. For example, an unknown span still has a framed field Set, but no known auxiliary
string against which to test a caret. Continue to check R6–R9, including all media uses.

An address that does not resolve supplies **no** input for a combination test. An R5
outside its string already settles the Text (47). Skip containment in R4. Likewise a
nonexistent link index settles under 30 without a body lookup. Set and vector property keys
have a required wire order. Their uniqueness is framing. Apply † to private S and F
keys. S7 ordering is a property of ranges. Tag lists accept unsorted unique keys.
An absent required table has no known address domain. A **present** empty table has size
zero. Absent V19 and V22 have the specified empty defaults. A bad index into any of
these empty lists is out of range. If the minimum table size also failed, apply the
order in §1. For instance an empty S2 settles the story before checking C1.

## 3. Vector and resource registry

K1–K4 and V1–V14 are revision 1 of the [vector ledger](../../crates/layer-core/src/package/vector_numbers.tsv).
K11 and V23 belong to revision 2. Count the other defined K and V entries below as newer required
vocabulary. Reserved entries have no assigned encoding. Use the package framing.
A record is U((kind << 4) OR flags), U id, Blob(properties). The single byte 00 ends
the innermost parent. A parent is followed by its children front to back and one End. A property
has the Set header, with class bits 0 Data, 4 Items, 8 Slots or 12 Nested. Items and Slots hold
consecutive U to extent **without a count**. Nested holds a record stream, also without a count.
Outer flag 1 means ignorable, 2 copy-safe, kind flag 4 parent. Kind bit 8 and property bit 16
are reserved. Unknown parents are atomic, including descendants and End.
The package counter `next_item` is a canonical decimal U64 string, required with `items`
and otherwise defaulting to 1. Its value is positive and greater than every nonzero record
identity and Items-class mention in the object stream, even in opaque and nested records.
These mentions reserve IDs. Only actual item records can satisfy V22. Local paints have
no object identity namespace.

| Kind | Flags | ID and properties |
| --- | --- | --- |
| K1 Path | 0 | Unique item. Required V1 Geo, V2 Rule defaults nonzero. V3–V6, V14, V25 optional. |
| K2 Fill, K3 Stroke | 0 | Anonymous 0 (Path read exception in 24). Required V7. Only Stroke can have V8–V12. |
| K4 Color | 0 | Anonymous 0 (Path read exception in 24). Required V13. |
| K5 Text | 0 | Unique item. Required V15, V16, V18. Optional V3–V6, V17, V19, V22. |
| K6 Contents | 0 | Anonymous 0. No defined properties. Inserts the enclosed ink once. |
| K7 Step | 0 | Anonymous 0. Required V21. |
| K8 Group | 4 | Unique item. Optional V3–V6, V17, V25, V26. Zero or more items then End. |
| K9 Gradient | 0 | Anonymous 0. Required V27. |
| K10 | — | Reserved for effects. |
| K11 Anchor | 0 | Anonymous 0. Required V23. Only once, first record of first chunk (§12). |

| Property | Flags | Value and absence |
| --- | --- | --- |
| V1, V2 | 0 | Path geometry and rule as above. |
| V3 | 12 | Path Paints, empty by default. Text and Group have steps (§10), default Contents alone. |
| V4 | 0 | Hidden B, false. |
| V5, V6 | 3 | Name Raw UTF-8 empty, locked B false. Lock restricts editing only. |
| V7 | 12 | Exactly one record, K4 or K9. Anything after it is trailing bytes. An unknown ignorable record with the parent bit and nothing after it stays one opaque record, as in released versions. |
| V8–V12 | 0 | Width U in 1/256 px below 2³¹ (256), cap E butt/round/square (butt), join E miter/round/bevel (miter), miter limit Q ≥ 1 (4), package width profile (uniform factors 1). Zero width contributes no stroke. Knot segments run below max(1, sum over subpaths of anchors if closed, otherwise anchors − 1), as in released versions, so a dot can carry knots. |
| V13 | 0 | Portable color, E sRGB/Display P3/Adobe RGB/ProPhoto, E encoded/linear RGB, four H unassociated red, green, blue, alpha. Alpha in [0,1], finite RGB including out-of-gamut values. |
| V14 | 1 | Live shape recipe, absent means ordinary geometry. Package kinds 1–4 or balloon kind 5 (§7). |
| V15, V16 | 8 | Exactly one object slot each, to S and R respectively. |
| V17 | 0 | Invertible M frame or group to parent, I. Root parent is the object's local plane. |
| V18 | 0 | Raw F Set. |
| V19 | 8 | Media table, empty. Each value is an object slot. A media key is the position here. A used key must resolve to the consumer’s required type. |
| V20 | — | Reserved. No original file or font capsule. |
| V21 | 0 | Step opcode and parameters (§10). |
| V22 | 4 | Link table, empty. Each value is a nonzero item ID in this object. A link index is the position here. Every entry resolves. An entry used by an understood F operand must name a K1 Path. |
| V23 | 0 | Invertible M J, exactly 48 bytes. |
| V24 | — | Reserved for stroke side. Centered strokes only. Dashes are reserved for a future property. |
| V25 | 0 | Closed Geo, Rule in item coordinates. Absent means no clip. |
| V26 | 0 | Q group opacity in [0,1], default 1. |
| V27 | 0 | Gradient (§10). |
| V28 | — | Reserved for linked frames. |

V15 references a `capy.text-story/1` resource whose entire decoded value is S. V16 references
`capy.text-result/1` containing R. No prefix, magic, length or version inside either Set.
Use package descriptors, stored-byte CRC and exact decoded size and consumption. Accept package
`raw`, `capy.lz4-bytes/1` (one raw block) and `capy.deflate-bytes/1` (one complete zlib stream).
Raw has empty data, compressed data has only `decoded_bytes` as a canonical decimal U64 string.
For new bytes write raw or smaller LZ4. Images use `capy.image/1`. Check the stored bound
against each descriptor before expanding the resource. Preserve its original encoding,
descriptor and stored bytes for reuse, including DEFLATE. Decoded contents alone cannot
reproduce that resource identity.

**Geo.** Read U positive subpath count. For each, read U positive anchor count, Byte flags
(1 closed, other bits unsupported), then the anchors. Each starts with Byte (4 × kind + 2 ×
incoming present + outgoing present), then Z dx, Z dy, then incoming and outgoing Z x,y offsets
in that order if present. Kinds are 0 corner, 1 smooth, 2 symmetric. Preserve other package
anchor kinds and treat as corners when editing. Points accumulate from (0,0) **across subpath
boundaries**. Handles are relative to that point. Absence means zero except an absent symmetric
incoming handle means the negative of the outgoing handle. Require absolute value below 2³¹
in grid units for deltas, points and handles, and exact H representation of the resulting
points and handle offsets in px. These are support bounds. Join successive anchors by cubic
segments through the outgoing and next incoming controls. Close back to the first on a closed
subpath. A single anchor makes a dot. Rule follows Geo only where specified.

**V12.** Only Path strokes can use the package width profile here. Read U positive knot count,
then for each knot U segment delta, Byte flags, optional H t, H left factor, optional H right
factor. Accumulate zero-based segment from 0 across subpaths, within U32. Flags 1 and 2 imply
t = 0 and 1 respectively and omit t. Both together are invalid. Flag 4 omits right and uses
left. Other bits require understanding. Require t in [0,1], nonnegative factors and strictly
increasing (segment,t) within the path. Offset each side by half width times its factor.
Interpolate linearly in segment + t and hold endpoints outside the knot range.

**Bindings.** Each Slots entry addresses the owning object's slot array. Each slot targets a
resource or `capy.image/1`. A slot resource has no outgoing record references. Keep unfamiliar
unused targets opaque. Each V22 entry must name a real item in the same object, including
items inside groups. A reserved or deleted ID below `next_item` is insufficient. Validate
against the complete object, independently of chunk boundaries, order, hiding and use.
Table entries alone imply no recursion. Resolve forward links after indexing the item stream.

No local value can contain a portable ID, raw object slot or item ID. Inside S and R paints
writers must never emit Items. Slots address V19 by position. F links use V22. Outer V3
uses ordinary package references. New local vocabulary must keep **all** external
dependencies in the outer tables, each image and resource in its own slot.
A required value violating this rule uses 66. For an ignorable extension check its class
framing and use 08 or 09. Even a well-framed Items list there creates no item dependency.
Check every V19 binding per Text, including when bytes are shared.

## 4. Admission limits

All maxima are inclusive. MiB means 1,048,576 bytes. Count the representation as stored, before
any reader deduplication or removal of defaults. Apply the same limits to newly encoded data.
An unchanged locked object or settled source can pass through without expanding it, even
when its decoded content exceeds local admission. A smaller device budget can interrupt an
operation without changing these format limits.

| Scope | Maximum and what counts |
| --- | --- |
| One story | 4 MiB for the sum of S1 bytes and all S7.5 reading string bytes, excluding length prefixes. Include repeated readings and overset. 16 MiB decoded S including all headers, styles, marks, strings and unknowns. |
| One frame | 16 MiB V18 value. 64 MiB decoded R including tables and headers. Local attribute, Blob and string extents are bounded by their containing value. Apply the vector property limit only to vector properties, including those nested in R. |
| Stored bytes | For either compressed encoding of S or R, at most 20 + floor(110 × `decoded_bytes` / 100) bytes of that resource. Use its declared decoded length, subject to the decoded maximum. Raw stored length equals decoded length. |
| Drawing | 512 MiB total decoded S and R resources across editable vector objects, once per distinct resource ID that a Text's V15 or V16 names. An S or R counts with its decoded length when both its stored and its decoded length are within their maxima above, even if parsing then settles its Text. If either exceeds its maximum the resource is kept without being read, counts zero and uses 06. Count each object on its own while reading it; its distinct S and R join the drawing total only if the object stays editable. A locked object costs nothing here, whatever order objects arrive in, and package admission still bounds the work. History is not a drawing: apply this budget to each state by itself in edits, undo, saving and recovery. No other slot is ever decompressed. Same bytes at different IDs count separately. F is inline. Images, vector chunks and package resources also obey their own package and project budgets. |
| Tables | 65,536 rows each in S2, S3, S4, R3 and R11. Count unused and duplicate rows. |
| Lists and sets | 1,048,576 rows per other List, attributes per Set and entries per V19 or V22. Also 1,048,576 **each** per S for S5 runs, S6 rows, S7 marks, reading pairs summed over marks and drawn replacement segments summed over marks. |
| Frame totals | 1,048,576 **each** per F for regions and all operand occurrences including exclusions. Per R the same maximum each for fragments, clusters, caret stops, contours, stored segments, instances, draws including groups, R8 shape references and R9 references. Sum across nested lists separately for each category. |
| Expanded ink | 4,194,304 units per R. Charge one per R8 opcode and one per reference in each R8 shape list and in R9, including repeats and images. For **each** instance reference also charge one per segment of its R6, including implicit closing lines. Count zero opacity and clipped ink. An image reference adds no segments and never replays an opcode. |
| Depth | Vector depth is the **sum** of open parents and active Nested property descents, at most 64. Independently allow 64 open R8 groups, 64 enclosing treatments and 64 enclosing fits. Count the current group or mark and equal nested ranges. |
| Vector object | 1,048,576 records in the main item stream including End, anonymous and unknown records. Exempt exactly one validated leading K11. Nested records never count against that main stream. Each Paints or steps stream introduced here admits 1,048,576 records including its nested descendants. Existing package streams keep their package limits. |
| Vector resources | 1…64 main records per nonempty chunk, including K11 and End. 64 MiB decoded per chunk, 64 MiB property block per record, 16 MiB per property value, 4,096 UTF-8 bytes per understood item name. No split record. |
| Geometry | 1,048,576 anchors per Geo across all subpaths. Package integer coordinate bounds and exact representability apply to every Geo. Each count in a recipe, grid or gradient also obeys the list limit, including generated repetitions and bubble counts. |

The list and Set limits apply to the local formats. For a vector property the package limits
govern its framing. Count each Set directly, including unknown tags. Local lists never span
resource or property limits. Reject a writer operation that would exceed even one applicable
bound. Exceeding a supported work bound never authorizes rewriting smaller data.

Start the object stream at depth 0. Charge a parent while inside its children through its End,
and a Nested descent for the entire nested stream, including an empty one. Process a parent's
own properties before opening its children. Retain enclosing parents across chunks and through
descents, even inside otherwise opaque parents. Return the charge at End or exit. For example,
62 enclosing groups, V3 and V7 reach 64. A further descent reaches 65. S and R paint streams
start at vector depth 0. Their enclosing local Blobs and R8 groups are separate. Apply the
combined rule to the vocabulary defined here. An object using only the prior package
vocabulary keeps its existing admission, including opaque subtrees. Do not tighten that
reader when adding text. Before adding new vocabulary check the resulting object as a whole.

For each of treatment and fit, count the longest chain of nonempty ranges containing one
another, including the outermost. Equal ranges nest in stored order. Use the range headers,
without following private addresses. A crossing alone adds no level and uses 37 or 39.
Never guess hidden topology after settlement.

A stored R6 segment is an explicit segment row. For expanded work add one closing line per contour,
even when its endpoints coincide. Count a reused list on each serialized occurrence. Apply analogous
bounds to generated output **before** committing an edit. Never multiply table sizes to allocate
a cross product. Check extents against remaining bytes, counts against minimum row widths, then
sums, products, indices, depth, closure and expanded work using checked arithmetic. Cache costs by
outline, bound searches and avoid recursive expansion of links or coverage references.
Decode lazily under the package memory budget. Do not recurse or allocate by unchecked
input. A declared extent beyond available bytes is broken even when the reader does not
understand its payload.

## 5. Story, fonts and styles

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| S1 text | Raw UTF-8 | Required. Empty allowed. Preserve exactly what was typed in logical order, including spaces, controls, joins, selectors and combining marks. |
| S2 fonts | List(Blob(D)) | Required, at least one. Requests, including fallback preferences. |
| S3 characters | List(Blob(C)) | Required, at least one. Effective character styles. |
| S4 paragraphs | List(Blob(P)) | Required, at least one. Effective paragraph styles. |
| S5 runs | List(U byte length, U S3 index) | Required. Positive lengths partition all S1 bytes on scalar boundaries, separators included. Exactly zero runs for empty S1. |
| S6 paragraphs | List(U S4 index, U insertion S3 index) | Required. One row per LF plus one, including empty and trailing paragraphs. LF belongs to the preceding paragraph. |
| S7 spans | List(U mark, E kind, Range, Blob(Set)) | Empty. See §6. |
| S8 writing | E horizontal-tb/vertical-rl/vertical-lr | Horizontal-tb. Independent of paragraph direction. |
| S9 next mark | U positive, strictly greater than every live mark | 1, possible only with no marks. Keep a spent counter even when S7 is empty. |

LF ends a paragraph. U+2028 forces a line within it. These are hard breaks. Normalize external
CRLF, CR and U+2029 to LF at input with an offset map for styles and marks. Never normalize the
saved bytes on read. Do not add case changes, substitutes, justification characters, generated
hyphens, spacing or marks to S1. Preserve explicit ZWJ, ZWNJ and tatweel.

A typed or pasted U+0009 is one source byte, one unpainted spacing cluster and a break
opportunity after it. Advance **4 em** in the inline direction using its own effective C2,
including F12 shrink, irrespective of the pen position. Never expand it to spaces. Give it
both boundary carets and no letter coverage. No kerning, tracking, justification expansion
or automatic gap applies to that advance.

### D · Font descriptor

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| D1 family | List(Str), at least one, each nonempty | Required. Preference order. |
| D2 subfamily, D3 PostScript name, D4 version | Each Raw nonempty UTF-8 | Each unknown. |
| D5 weight | Q in [1,1000] | 400. |
| D6 width | Q positive ratio of normal width | 1. |
| D7 slant | E upright/italic/oblique, only oblique adds Q angle strictly between −π/2 and π/2 | Upright. Positive leans the top right. Oblique zero remains oblique. |
| D8 face | U zero-based face number in the file | 0. |
| D9 digest | Hash of the whole unchanged font file | Unknown, including a face usable only through a system API. No claim of exact identity by name. |
| D10 catalog | Raw ASCII, 1…128 bytes, first character a lowercase letter or digit, others lowercase letters, digits, dot or hyphen | No catalog binding. An assigned ID is immutable. |

### C · Character style

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| C1 face | U S2 index | Required. |
| C2 size | Q positive px per em | 16. |
| C3 paint | Raw Paints | One opaque encoded sRGB black Fill. An empty list adds no paint and keeps coverage. |
| C4 language | Raw ASCII, 1…128 bytes matching `[A-Za-z0-9]{1,8}(-[A-Za-z0-9]{1,8})*` in full | `und`. Never replace a stored tag with the device locale. |
| C5 tracking | L between adjacent typographic units | 0 em. |
| C6 kerning | E metrics/optical/off | Metrics. S7.0 overrides. |
| C7 leading | L strictly positive | Auto, P8 × C2. A specified length equal to today's auto remains fixed in its own unit. |
| C8 baseline shift | L positive toward ascent | 0 px. |
| C9 scale x, C10 scale y | Each Q positive, glyph-local horizontal and vertical ratios | 1 each. |
| C11 case | E normal/uppercase/small caps/lowercase/capitalize | Normal. Map display changes back to the source. |
| C12 position | E normal/superscript/subscript | Normal. |
| C13 synthesis | Byte mask bold 1, italic 2 | 0, neither. |
| C14 decoration | Byte mask underline 1, overline 2, strike 4 | 0, none. |
| C15 orientation | E mixed/upright/sideways | Mixed, active in vertical writing. |
| C16 features | List(Tag4,U value ≤ 4,294,967,295) | Empty. Missing feature follows shaping defaults, explicit 0 disables it. |
| C17 axes | List(Tag4,H design coordinate) | Empty. Missing axis uses font default subject to C18. Zero is a requested coordinate. |
| C18 optical size | E auto/font default | Auto. Explicit `opsz` in C17 wins. |
| C19 overlap | E joined/stacked | Joined. See §8. |
| C20 emphasis | E dot/sesame/own, only own adds Str of 1…256 UTF-8 bytes without a hard break, then E auto/over/under for all kinds | Off. A present 0 mark is a dot. |
| C21 digits | E as typed/Western/Arabic/Persian | As typed. Map decimal values to the series starting U+0030, U+0660 or U+06F0, respectively. |
| C22 underline side | E auto/left/right | Auto. In vertical text right for Japanese and Korean, left for Chinese and otherwise left. Horizontal uses normal underlining. Strike stays centered. |
| C23 stand-in | U S2 index, Q size ratio, Q width ratio, List(Tag4,H) axes, List(Tag4,U) features, Byte synthesis as C13, Opt(Str ASCII language as C4), Opt(E case as C11) | Absent, no stand-in accepted. |

A color glyph keeps the font’s colors even with empty C3. Apply no C3 paints to it. Where the font requests foreground, use the first solid C3 Fill or opaque black. Outline its coverage with S7.1 field 8 or a live step.

Read C4 and C23 language in either case. Compare and write in ASCII lowercase, including script
and region. Do not check a registry or infer validity from the installed locale data. A future
subtag is ordinary data. For C20 own, create one extended grapheme. Read by byte length, UTF-8
and the absence of LF and U+2028 alone. The length excludes the prefix.

Within any feature or axis list, tags are unique. Accept unsorted input, write ascending raw tag bytes.
Preserve requested values when a selected face lacks an axis, clamps it or substitutes a font.
The actual coordinates go in R3. Grapheme and Unicode property decisions use the data identified
by R2 when composing. A different Unicode release alone cannot invalidate existing ink.

**Stand-in (C23).** An accepted stand-in is saved with the style so words edited later keep
their size and face whatever the substitution table says by then. C1, C2, C4, C9–C11, C13,
C16 and C17 keep the request; they are what the painter sees and what files for other programs
name. While C23 is present:

- **Face.** Its S2 row is the face to use, found by D9 and D8 or by D10 with D5–D8. C1 only says
  what was asked for. A missing C1 face alone never asks the painter again, and an edit never looks
  the substitution table up again.
- **Axes.** Its list is the complete list for the stand-in and replaces C17 there. `opsz` in the
  list wins over C18. Otherwise C18 decides it as for any face. A numeric glyph replacement (S7.1)
  still uses its own exact face and the C17 of the style.
- **Features.** Its list wins over the same tag in C16, zero included. The rest of C16 applies.
- **Synthesis.** Its mask replaces C13, including 0.
- **Language.** It chooses the letterforms in the font and nothing else. Absent uses C4. Case
  mapping, line breaks and punctuation always use C4.
- **Case.** Present, it replaces C11 for display. Absent uses C11. S1 never changes. For example
  `i` with C4 `tr`, C11 uppercase and both absent shows İ.

A wght 500 in the list is a request like any other. Carlito has separate files for 400 and 700, so
D selects the file, and R3 records the axes that the file has, here none.

Everything the painter measures in em or as a share of the size uses C2: auto leading,
tracking, tabs, indents, East Asian gaps and combined cells. Only what comes from the face is
multiplied by the C23 size ratio: ink, origins, offsets, ascent and descent, natural advances
and metric kerning. The C23 width ratio multiplies glyph x like C9 and comes after a `wdth`
axis, so the substitution table names what is left after the axis. Never apply either ratio
twice. For example, Lato 100 px drawn as Carlito at 1.12 is shaped at 112 px; auto leading
stays 120 px, 0.1 em tracking stays 10 px, and a tab stays 400 px. With F12 at 0.75 the letters
are shaped at 84 px, a reading that inherits the style at 42 px, a reading with the same style
of its own at 84 px, and a 1 em indent is 75 px. The width ratio applies along the letter's own x
before a sideways turn, natural advances included. It never changes the height of an upright cell.

Write C23 when the painter accepts a stand-in or an import lays words out for the first time,
never on read. Copy, split, merge and undo carry C23. Only a new stand-in, a change of font family,
weight, width, slant or axis, or Use Original Font replaces or removes it. Remap both C1 and C23 S2 indices when interning C.

**Displayed font size.** For every size the painter sees or enters, let T be W × the chain of
V17 placements from the outermost group through the Text, with absent factors I. For linear
coefficients a,b,c,d of T the scale is √|ad − bc|. Show C2 × scale in canvas px and store a
typed size divided by that scale in C2. Include each matrix once, even after a canvas resize
or reflection. Zoom, C9/C10, fit, letter transforms and V3 never change this conversion.

### P · Paragraph style

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| P1 alignment, P2 last line | Each E start/end/center/left/right/justify | Start each. P2 only on the last line of a justified paragraph. |
| P3 direction | E auto/ltr/rtl | Auto, first strong per paragraph, otherwise LTR. |
| P4 first indent, P5 start indent, P6 end indent | Each signed L | 0 px each. Add P4 to P5 on the first line. |
| P7 paragraph spacing | L before, L after, both nonnegative | Both 0 px. Add adjacent spaces. |
| P8 auto leading | Q positive multiplier | 1.2. |
| P9 breaks | E ordinary/even | Ordinary. Even balances legal lines only. |
| P10 hyphens | E off/on | Off for automatic hyphenation. Typed characters remain. |
| P11 mixed sizes | E baseline/top/center/bottom | Baseline horizontally, center vertically. Explicit 0 always means baseline. Align in the line band from ascent to descent. Align before applying C8. Include the shift in the occupied band. |
| P12 upright numbers | U longest digit run 0…4, B combine punctuation pairs | 0 and false. Each switch is independent. New vertical Japanese text writes 2 and true. |
| P13 break rules | E auto/strict/normal/loose | Auto, strict for Japanese, normal otherwise. |
| P14 hanging stops | E off/when needed | Off. |
| P15 punctuation width | E auto/full/half | Auto, language and font metrics. Full and half request 1 and ½ em cells. |
| P16 gap beside Latin | Nonnegative L | Automatic by the East Asian neighbor, ¼ em Japanese, ⅛ em Chinese, 0 otherwise including Korean. Explicit zero disables the gap. |
| P17 Korean breaks | E words/syllables | Words. |
| P18 justification | E auto/spaces | Auto, try eligible Arabic joins before spaces. |

Resolve each em in P4–P7 against the paragraph's **S6 insertion C2** multiplied by the
frame's effective F12 shrink ratio. This includes empty and trailing paragraphs. A differently
styled first letter never changes that basis. Resolve each side of a paragraph boundary in its
own paragraph before adding the spaces. A px value stays fixed during shrink. For example at
24 px and ratio 0.75, a 1 em first indent contributes 18 px, and 6 px start indent gives 24 px.

Start and end follow P3. Left and right use physical sides horizontally, low and high stations
vertically or on curves. Justify on an unbounded line acts as start. Preserve inactive fields when
direction, language or alignment changes. Write an explicit P11 choice even if it matches the
current direction's default.

## 6. S7 spans

Each row has a unique, stable mark, kind, nonempty S1 Range and Blob(Set). Sort by start ascending
then end descending. Equal ranges keep their outside-first order, including after an edit makes
ranges equal. The mark has **no** ordering meaning. Allocate S9 then increment it, without reuse,
even after deletion. Undo restores the counter. Exhaustion prevents allocation. Never merge adjacent
marks. Every kind has the same header and enclosed Set framing. Unknown kinds settle the
Text. The private range and identity checks in §1 apply only while source stays readable.

A letter at creation is an extended grapheme with its marks or a required shaping unit (§8).
Isolate an optional ligature component when needed. Create marks on whole letters except pen
positions, which can address source scalars. Stored boundaries are checked against UTF-8, without
reshaping with the reader's fonts. If shaping binds components together, act on the unit once.
A visual edit selecting one component of a required ligature expands to the whole unit including
attached marks. If existing requests cover only parts after reshaping, take the treatment stack
at the first base and retain every original range for later edits. A relative pen offset alone allows an optional ligature. Separate optional ligature components wherever S7.1 requires independent letters or the components have different C3 paints. Preserve required shaping and surrounding context.

### S7.0 · Pair

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| 1 seam | U byte offset from span start, strictly inside at a scalar boundary | Required. The two parts name adjacent units in one paragraph. No hard break. |
| 2 kern | L, em from the preceding logical unit | Manual 0. An absent **pair** leaves C6 in effect. |

Seams are unique by absolute S1 offset. A pair replaces automatic kerning at the seam.

### S7.1 · Treatment

Treatments are nested or disjoint. For two equal ranges the earlier treatment encloses
the later. An each-letter treatment cannot contain another treatment or carry field 5 or
9, even a zero advance. A whole treatment can enclose an each-letter treatment. Different
nonadjacent selections receive separate treatments with the combined move for each. Inner
results are inputs to outer treatments.

| Field | Payload | Absence and meaning |
| --- | --- | --- |
| 1 unit | E whole/each letter | Whole applies once to its targets. Each letter applies the same visual settings separately to each targeted letter. |
| 2 pivot | E baseline start/center, L inline offset, L descent offset | Baseline start, 0,0. Center is the center of the union bounds of the targeted untransformed advance cells. |
| 3 transform | Q scale inline, Q scale descent, Q shear, Q turn | 1,1,0,0. Signed scales, including zero. Shear is inline displacement per unit descent. |
| 4 move | L inline, L descent | 0,0. Write em for a size-relative move and px for an absolute one. |
| 5 advance | L delta | 0. Create on one letter in whole mode. Apply once at the trailing edge of the range, even if it grows. |
| 6 hidden | B | False. Hidden retains advance and selection, contributes no ink or silhouette. |
| 7 order | Z | 0. Lower paints earlier among immediate siblings (§8). |
| 8 paints | Raw nested K2, K3 and K6 records | Contents alone. Exactly one Contents when present. Plain Contents alone is equivalent to absence. No K7 or run-relative gradient here. |
| 9 replacement | E glyph/drawing then the corresponding tuple below | No replacement. Use the original letter. |
| 10 opacity | Q in [0,1] | 1. Below 1 isolate the finished piece and multiply alpha once. Zero leaves nonhidden geometry available for enclosing paints and R9. |

For a glyph store U S2 index and U gid 0…16,777,215 inclusive. Require D9 and the exact D8 face
(default 0). A face without a whole-file digest cannot supply this replacement.
Use the base C17 axis requests. The gid is an index in that face only. Verify membership
when authoring or recomposing with the exact face. Never replay it on another face.
For a drawing store one **Outline** as in R6 (including its rule, in em) then Q advance
in em, nonnegative, zero for no advance. The replacement targets one letter.
Retain its S1 source for search and editing. Apply field 5 to the replacement advance.
A drawing keeps the replaced letter's line metrics, including ascent, descent and leading.

For composition, each letter has the effect of a separate whole treatment with the same visual settings on each targeted source letter, in the same enclosing treatments. Keep the stored marks and ranges. Before fitting, separate optional ligatures across treatment edges and between letters inside each-letter ranges. Preserve optional ligatures elsewhere when shaping permits. Keep a grapheme with its marks, a required shaping unit and a combined upright cell intact. All display forms of one source letter share its treatment. A space supplies a cell even without ink.

A visual treatment targets a letter if the first base of the letter lies in its half-open S1 range. Use the start of the unit if it has no base. First and last follow increasing S1 byte position across all fragments, including in right-to-left text. For a whole treatment use the first placed target's basis and effective C2 for its pivot, transform and move. For each letter use that letter's own basis and effective C2. A combined upright cell uses the largest effective C2 of its characters. For a letter with several cells use its first in logical display order. Use the local basis at the station on a path. Baseline start is the origin of that cell. Center uses the frame-axis bounds of all the target's placed advance cells before treatments. Include occupied spaces and hidden cells. Exclude hard breaks, overset, readings and separate decorations. With no placed target there is no visual effect.

Add the pivot offsets in that basis. Subtract the pivot, scale, add shear times scaled descent to inline, rotate, restore the pivot and add the move. A whole transform acts once across all fragments with the same pivot. Apply inner transforms first. Once the shaping units are established, only fields 5 and 9 change fitting. Apply field 5 once at the logical trailing edge using the last letter's effective C2, subject to §8.

Each reading pair belongs to the base letters containing its source characters. Apply the common enclosing treatments of all those letters to its reading, using the same transforms, pivots and pieces as the bases. Count each application of each-letter as a distinct whole treatment. A treatment on only some of the base letters leaves the reading in place. Suppress its ink and silhouette when all its base letters are hidden. Keep the reading cells and insertion positions. Resolve membership separately per pair even in Together and when several pairs share a combined cell. Keep the pair's own style and addresses. Transform its ink and caret positions, leaving its placed cells in the coordinates of §9. Emphasis and each portion of a decoration follow their own base.

### S7.2 · Pen and S7.3 · Fit

| Kind and field | Payload | Absence and meaning |
| --- | --- | --- |
| Pen 1 x, 2 y | Each Q in frame px | Each current position. Either present starts a new anchored chunk. Zero sets that coordinate to the origin. |
| Pen 3 dx, 4 dy | Each L in frame x and y | 0. Add after absolute positions. Carry into following positions in the chunk. |
| Pen 5 anchor | E start/center/end | Inherit alignment at the chunk start. |
| Fit 1 length | Q nonnegative px | Required. Target advance, including zero. |
| Fit 2 adjust | E spacing/stretch | Spacing. Stretch also scales the glyphs along the inline axis. |

**Pen.** Store exactly one source scalar as the range, from its first UTF-8 byte to the
next boundary. Act once at its start. Resolve dx and dy in em from that scalar's S5 style
and effective C2 after shrink, even inside a ligature. Combine coincident settings per axis
before writing. One pen at most per start. Keep inactive fields across frame changes.

- **Point.** An absolute coordinate resets just that axis. Then add dx and dy. An absolute
  reset or explicit anchor starts a chunk, anchored as a unit after measuring. Relative
  offsets alone carry through the chunk without breaking optional ligatures. A pen with
  no fields only prevents joining across that boundary. When a new absolute position
  requires a split, isolate the unit where legal. Inside an indivisible glyph only the
  first scalar sets position and rotation. Carry later relative moves to the next origin.
- **Path.** Use point rules in an unrolled plane. Measure from the anchor station supplied
  by F4, F5 and P1 (§7), adding that origin once. Horizontal x resets the inline coordinate
  and dx advances it. Ignore absolute y. Carry dy along the normal (−ty,tx) for directed
  unit tangent (tx,ty) in y-down coordinates. Vertically use y and dy along the path,
  ignore absolute x and carry dx along (ty,−tx). An ignored axis alone never starts a
  chunk. Apply the normal displacement at each midpoint after F7 alignment. Reversing
  traversal changes the basis. F6 flip changes alignment side only.
- **Box and area.** Automatic wrapping leaves pen positioning, chunk anchors and join
  suppression dormant. The frame and paragraph own line starts. On SVG import fold the
  initial current position of an inline-size box into its placement. A shape-defined area
  uses its own intervals. See §14.

**Fit.** Ranges nest or are disjoint and never contain LF or U+2028. Resolve inside first,
including equal ranges in reverse stored order. Treat an adjusted inner range as one unit
for outer spacing. Distribute the difference evenly across eligible inter-unit gaps,
preserving joins. With no gap, spacing makes no change. Stretch by target divided by
measured length including adjusted descendants. Leave zero measured length unchanged.
Carry the change into following origins up to the next absolute reset. Fit and treatment
nesting are independent. A fit and a treatment can cross.

### S7.4 · Upright group and S7.5 · Reading

| Kind and field | Payload | Absence and meaning |
| --- | --- | --- |
| Upright 1 mode | E combine/separate | Required. Combine makes one horizontal cell. Separate suppresses automatic combination. |
| Reading 1 pairs | List(U base byte length, Str reading), at least one | Required. Positive base lengths partition the range exactly on S1 scalar boundaries. A reading may be empty. |
| Reading 2 layout | E apart/together/Zhuyin | Apart. Place each reading on its own base, space a continuous reading across consecutive pairs on this line, or place phonetic signs vertically beside their base, respectively. |
| Reading 3 style | U S3 index | Inherit the first base letter's style **per pair** at half C2, or three tenths of C2 for Zhuyin. A present index, even 0, supplies the full explicit style including size. |
| Reading 4 side | E auto/over/under | Auto means over. For Zhuyin retain field 4 inactive and always stack the signs to the right of the base. |
| Reading 5 overhang | E auto/none | Auto. Allow extension into unused neighbor space only when clear. None reserves the full advance. |

Without an explicit reading style, use half the size of the first base letter of each pair, or 30% for Zhuyin, with a minimum of 1 px.

Upright ranges never overlap one another. Reading ranges never overlap one another. The two kinds
can coincide. Neither an upright range nor a reading pair can contain a hard break. Create pairs
on whole graphemes. Only break between pairs and never inside a combined cell. For overlapping
constraints the break must satisfy all of them. In horizontal text upright fields stay dormant.
Changes to bases, insertion at boundaries and partial copies follow §11.

## 7. Frame, links and balloons

| Field | Payload | Absence and applicability |
| --- | --- | --- |
| F1 kind | E point/box/path/area | Required. |
| F2 size | XY positive width, height | Required only on box. |
| F3 curve | Raw Geo, one open or closed subpath of positive length | Required only on path. |
| F4 start | L | 0 px, path only. |
| F5 end | L | Auto, path only. A specified 0 is station 0. |
| F6 flags | Byte mask reverse traversal 1, flip normal side 2 | 0, path only. |
| F7 align to | E baseline/ascender/descender/center | Baseline, path only. Center is midway between ascender and descender. |
| F8 block alignment | E start/center/end/justify | Start, box and area only. One row justified acts as start. |
| F9 sizing | E fixed/auto-block | Fixed, box only. F2 records the last composed extent. |
| F10 regions | List(List(Operand), Padding), both levels nonempty | Required only on area. Flow through regions in order. |
| F11 exclusions | List(Operand, Q nonnegative outward distance in px) | Empty, box and area only. Zero still excludes the shape. |
| F12 fit | E fixed/grow shape/shrink letters, Q minimum ratio, Q maximum ratio | Fixed, 1,1. Box and area only. Both ratios positive, minimum ≤ maximum. |

Fields confined to a known kind are forbidden on the other known kinds. Point (0,0) anchors
the first baseline. Wrap only at authored breaks. Box (0,0) is the upper left. In horizontal
writing the first baseline stands below block start by the height of the letter d, the greatest on
that line, each from the outline in its own font at its own size and C10. A font without a d uses
its typographic ascender. C8 and the raise of C12 do not count, the smaller size of C12 does. In
columns the middle of the first line stands half an em from block start. Add the lanes of readings
and emphasis marks on that side and never spare leading. Marks may stand out above the box, nothing
is clipped there.
The step from one baseline to the next is the largest C7 of the later line, at least 1/100 px,
also where its letters are taller. Only readings and emphasis marks widen a step, to the room
they need between the letters.
F9 auto-block wraps to width horizontally and height vertically. Measure block extent without
a block limit, including paragraph spacing and at least an insertion line for empty text.
Hold the top in horizontal-tb, right in vertical-rl and left in vertical-lr. For vertical-rl
postmultiply V17 by translation (old width − new width, 0) when replacing F2. Publish together
even under shear or rotation. Growing 40 to 64 at x = 100 thus gives x = 76, right edge 140.

Path stations are directed and unwrapped. Reverse changes the start and tangent before measuring.
For a read-time comparison take absent F4 as 0 px. Compare only a **present** F5 in the same
allowed unit as F4, before clamping. A smaller value settles. Never measure a curve on read.
A cubic is constant exactly when all its controls and endpoints coincide. F3 needs at least
one nonconstant segment, including the closing segment where present. A single-anchor
dot has none.

When composing, multiply fractions by full arc length. Auto ends at the endpoint on open
paths and one lap beyond start on closed paths. Clamp both stations to the open extent. On
a closed path take at most one lap of positive difference, reducing only the starting position
modulo length after subtraction. A resolved end at or before start gives an empty line, even
when a mixed-unit comparison or open Auto put it earlier. Never wrap a negative difference.
At F4 = 120% on an open path, Auto leaves zero capacity. On a 100 px loop,
80 to 120 traverses 40 px across the seam. Flip changes the side for alignment without mirroring
glyphs. Place rigid cells tangent at advance midpoints, rotating local inline onto the directed
tangent. Turn a combined upright cell as one, including its internal stops. Each reading letter
has its own station (§8). Vertical down on a downward line is unchanged. P1 anchors a point line, aligns within
the path window or operates on each available line piece. On a directed path the low station
is F4 and the high station is the resolved F5, after limits. P1 start binds to low for LTR
and high for RTL. End binds to the other station. Center binds to the midpoint. Lay out the
visually ordered cells in increasing station order. Bidi direction alone never reverses F3.

### Operands and fitting

- **Operand 0** is E 0, closed Geo, Rule, invertible M from the Geo to the frame.
- **Operand 1** is E 1, U V22 index, U part key. Key 0 takes the full filled V1 with V2,
  including tails, even without a recipe. A positive key selects a single balloon body without
  its tails. It requires a usable V14 kind 5 and a live body with that key. When used as a region
  operand, a `burst`, `cloud`, or `wavy` body is clipped to its smooth core: the ellipse with
  the same center whose radii are `rx − i`, `ry − i` for `cloud` and `rx − d·m`, `ry − d·m` for
  `burst` and `wavy` (using `i`, `d`, `m` from V14 kind 5), rotated and scaled with the body.
  Exclusions, key 0, and `ellipse`, `rounded rectangle`, and `drawn` bodies use the full outline.
- **Padding 0** is E 0 and four nonnegative Q px left, top, right, bottom. Inset the union by
  requiring the rectangle extending these distances around each admitted point to fit inside it.
  **Padding 1** is E 1 and one nonnegative Q px, using a disk instead. Zero leaves the edge.

For each region clip every operand by its own cuts, take the union, intersect it with the cuts of the
groups around the Text, inset, then subtract every exclusion expanded by its distance in frame px. The
own cuts of an operand are V25 on its path and on every group around that path. They never touch
another operand. An exclusion is clipped by its own cuts the same way. Apply exclusions to the box too. The region
uses the filled outline, closing open subpaths for filling and ignoring strokes and visibility.
Resolve links in the nearest common parent before its steps. Bring both sides there via
their V17 placements and intervening affine group steps, then invert the frame side.
The Text's own steps are visual only. A branch-specific group bend, grid or perspective
between either item and that parent settles the link, even if the particular settings
look affine. Author links on the same side of such a step. No inverse is needed for a
shared ancestor's steps. A shared fold cannot by itself prevent editing the words.

Words in a region stay where they can be seen. The groups around the Text also constrain an owned
operand, so detaching keeps the same space. A cut does not constrain a box without regions or a
point text.
Test the candidate points in each cut's plane, mapping forward through the applicable steps to the
cut. A common group cut after a bend uses the forward image, never a choice between inverse branches.
If detaching cannot preserve the resolved constraint, refuse that edit (§11).

Compute free inline intervals across the **entire** occupied band including readings, dots and
shifted metrics. Fill intervals in paragraph progression order before advancing the row. Use
each region in F10 order, even when a different region is physically closer. A hard break
finishes the row. Keep a consumed trailing space with its measured advance in that fragment,
and a consumed hard break there at zero advance. Apply P1 within each interval using its
consumed advance including spaces. Apply F8 to the occupied rows per region, using its usable
block extent after padding and cuts. Recompute the intervals at the **aligned** bands. Refit
the text to those intervals, even when centering splits a formerly continuous line.
Never flow into a cut, inset or exclusion. In an area using **even** line breaks, a hard-break
segment that wraps onto more than one line avoids leaving a single letter (grapheme cluster,
excluding whitespace and Unicode punctuation) alone on a line: a slot that fits at most one letter
while more letters follow in that segment is skipped, and even balancing requires at least two
letters per line whenever a valid split exists. **Grow** treats a layout that breaks this as not
fitting yet and keeps growing; only when the maximum ratio still cannot satisfy it, or when
avoiding single-letter lines causes **Fixed** or **Shrink** to lose fit, does the unconstrained
layout stand. When no legal placement remains after the emergency
breaks in §8 and the permitted fit adjustments, stop R1 before the first unfitted indivisible
unit and retain all unconsumed source.

- **Fixed** requires both ratios 1. **Shrink** uses ratios ≤ 1 and scales effective em sizes
  together, leaving explicit px lengths unchanged. Choose the largest ratio fitting the story,
  or the minimum with overset.
- **Grow** uses ratios ≥ 1 on an area with at least one positive linked body key in F10.
  Scale those bodies about their pins from unscaled masters. Other operands stay fixed. Choose
  the smallest fitting ratio, or the maximum with overset. Only one Text may own growth on a
  particular (Path ID, body key). A second reference in that Text applies the ratio only once.
- Use R10 as the applied ratio on open, never as a new master. F9 auto-block uses fixed F12.
  Resolve a change to a shared body, tails, editable dependents, V1, V14, R and bindings atomically.
  No feedback loop may use an already grown outline to resize its own master. Collect growth
  claims for the whole object before resolving conflicts. Never choose an owner by load order.

### V14 kind 5 · Balloon

V1 and V2 always carry the finished path and rule. The optional recipe is Byte 5, U next key,
List(Body), List(Tail), then the package's 16-byte fingerprint. Use the first 16 bytes of SHA-256
of the encoded K1 kind word followed by the package's canonical V1–V4 properties including
headers in tag order (omit default V2, empty V3 and false V4). Exclude ID, outer length and V25.
Keys are positive and unique across bodies and tails in a recipe. Next key starts at 1 and always
exceeds all issued keys. Delete without reuse, restore by undo. Require at least one body.
Check the counter against live keys. Past issuance is a writer rule.

| Row | Fields in order |
| --- | --- |
| Body | U key, E kind, Rect unscaled frame, Q rotation about its center, XY pin in path px, Q current positive scale, Blob(kind parameters). |
| 0 ellipse | Empty parameters. Inscribed in the frame. |
| 1 rounded rectangle | Four Q radii in px clockwise from top left, nonnegative, adjacent sums at most their side length. |
| 2 burst, 3 cloud, 4 wavy | U repetitions ≥ 3, Q depth in [0,1), Q phase in radians clockwise from the top. |
| 5 drawn | Closed Geo, Rule in unrotated path coordinates, complete unscaled outline with holes. |
| Tail | U key, E pointed/round/bubbles/link, U body key, Q attachment fraction in [0,1), Geo single open positive-length centerline, Q positive base width in px, Blob(kind parameters). |
| 0 pointed, 1 round | Empty parameters. |
| 2 bubbles | U positive count, Q last diameter as a fraction of base width in (0,1]. |
| 3 link | U other distinct body key, Q attachment fraction in [0,1), Q positive other base width in px. |

For patterned bodies write `rx`, `ry` for the frame's half-width and half-height, `m = min(rx, ry)`,
`n` for repetitions and `d` for depth. Every ellipse builds its own 256-step polyline length table
`L[0…256]` clockwise from the top over equal parameter steps; the frame ellipse's table is used
only for cloud inset `i`, and every inset ellipse builds a fresh table for its stations. Take the
nonnegative remainder of `phase` modulo `2π` first, then divide by `2π` for the starting fraction
`f₀ ∈ [0, 1)`. Number the `K` vertices clockwise from `0` (`K = n` for cloud, `2n` otherwise),
with interval `k` running from vertex `k` to `(k + 1) mod K`, keeping that numbering even when a
station wraps past `2π`. For each station take the wanted length `z = wrap(f₀ + (k + h) / K) · max(L[256], 10⁻¹²)`
(`h = 0` for vertices, `½` for wavy midpoints), pick the first table entry `j ∈ 1…256` not shorter
than `z` (or `256` if none), and linearly interpolate the parameter angle using `10⁻¹²` px as the
floor for total length, table step length, normal length, and cloud chord length. The frame sets
the size of the unrotated shape: burst and cloud stay inside it, wavy may stand out by a fraction
of a pixel, and at depth 0 a burst is a polygon with `2n` corners. An outline may cross itself near
depth 1 and is filled with the nonzero rule. **Burst** uses an ellipse with radii `rx − s` and
`ry − s`, `s = d·m`, with `2n` vertices; even vertices move outward along the ellipse's unit normal
by `s`, joined by straight edges. **Wavy** uses an ellipse with radii `rx − a` and `ry − a`,
`a = d·m/2`, with `2n` vertices and midpoints half a step on along the same ellipse; each midpoint
moves along its outward normal by `+a` on even intervals and `−a` on odd intervals, and endpoints
`B, C` join through the moved midpoint `D` by a quadratic with control `2D − (B + C)/2`. **Cloud**
takes the frame ellipse's perimeter `P = L[256]`, sets `i = d · min(P / (2n + 2π), m/2)`, and
places `n` feet on the ellipse with radii `rx − i` and `ry − i`; each puff joins consecutive feet
`A, B` of chord width `c = max(‖B − A‖, 10⁻¹²)`, unit tangent `T` and outward normal `N` with
height `d` times half its foot width but at most `i`, i.e., `u = min(d, 2i/c)`, as one cubic with
outgoing handle `(c/3)((1 − u²)T + 2uN)` at `A` and incoming handle `(c/3)(−(1 − u²)T + 2uN)` at
`B`. Close at vertex 0. An edit whose outline has no filled area is refused; saved V1 geometry is
kept intact on read.

Rotate every unscaled body, including drawn geometry, about the center of its stored frame.
Then scale about its pin in path coordinates. Scale 1 keeps the rotated master. The scale
of a growth-owned body matches the owner's R10.
A newly created body starts at 1, with its pin at the center unless the painter specifies another point.

Measure attachment by directed length on the first contour from its first point (ellipse top,
rounded top edge after the top-left corner, patterned first vertex, drawn first anchor), clockwise
for generated shapes. Centerlines store master coordinates. Move their start to the resolved
attachment and a link's end to the other attachment, translating adjacent handles with the ends.
A free tip stays put. Along normalized length taper a pointed ribbon linearly to zero, a link
linearly to the other width. Round keeps its width and ends in a semicircle. For bubbles with `count = 1`, place one disk at directed length fraction `1` (the tip, or the
attachment point if the resolved centerline collapses to zero length) with diameter
`base width × last fraction`. For `count = n > 1`, flatten both the parent body's outline and the
resolved tail centerline to polylines at `0.15` path px tolerance (straight segments as single
chords) and normalize the parent body's rings by its fill rule, keeping holes. Measure directed
length `L` along the flattened resolved tail's chords and evaluate any fraction `f ∈ [0, 1]` by
linear chord-length interpolation of the original cubic segment's curve parameter `t`; if `L = 0`,
place all disks at the attachment point. A point `p` is clear of the parent body when it lies
outside the normalized rings by parity (an even number of rings contain `p`) and its Euclidean
distance to every segment of every normalized ring, including holes, is at least `base width`.
Let `f₀ = 1 / n`, `r₁ = base width / 2`, and `r₂ = r₁ · (1 − (1 − last fraction) / (n − 1))`
(the radii of the first and second disks). Accept `f_clear = f₀` if the point at `f₀` is clear;
otherwise scan `[f₀, 1]` in `64` equal steps `f_k = f₀ + (1 − f₀) · k / 64` (`k = 1…64`) through
the tip, take the first step `k` whose sample is clear, bisect the blocked-to-clear interval
`[f_{k-1}, f_k]` `14` times (setting `hi` to the midpoint when clear and `lo` otherwise), and return
the clear end `hi` as `f_clear`; if no sample through `1` is clear, set `f_clear = 1` (the tip).
Cap the first center's distance along the tail at `max(L / n, L − (n − 1)(r₁ + r₂))`, giving
`f_start = min(f_clear, max(f₀, 1 − (n − 1)(r₁ + r₂) / L))`. Place disk `i` (`i = 1…n`) at directed
length fraction `f_start + (1 − f_start) · (i − 1) / (n − 1)`, with `t = (i − 1) / (n − 1)` and
diameter `base width × ((1 − t) + t × last fraction)`.
Union filled bodies and tail shapes, keeping holes where uncovered.
Save the evaluated result on the V1 grid. Never regenerate it on read.

A missing body key or a tail key cannot supply a body. A bad reference inside a recipe
makes the recipe unusable. Keep the complete V14 bytes and draw V1. Settle users of a
stale, unreadable or inconsistent balloon recipe and any positive-key user without a usable
body. Key 0 alone on a plain path needs no recipe. Never use a row position as a key.
While any Text depends on a balloon recipe, refuse edits that would drop it, including
a style change that invalidates the fingerprint, unless the same transaction safely unlinks or
takes apart the assembly. A balloon using only ignorable V14 on a plain path needs no anchor.

## 8. Composition

These are composition and editing rules. The composer chooses glyphs, spacing and breaks.
R records the actual choices. Validation never
requires running a particular shaper, installing a face or reproducing its measurements.

1. Resolve paragraphs and direction on S1, respecting isolates, controls and paired brackets.
   Retain a source map across case expansion, feature substitution, generated ink and reordered
   glyphs. For new input choose C4 from the selected style, keyboard, neighbors (preceding then
   following), then app language. Han alone cannot determine language. Use C4 of the S6 insertion
   style for paragraph conventions. Keep the exact regional tag for each run. For example,
   `zh-hant-cn` uses Traditional letterforms and mainland placement of stops, while `zh-hant-tw`
   uses Taiwan placement. Store the actual result.
2. Resolve upright cells on the source before splitting by C, face or display digits. Then apply
   case and C21 for shaping. Digit substitutions keep source direction and ordering. Shape with
   surrounding context. Resolve required ligatures and associated marks in **one** covering face,
   preferring the first base letter's face. Keep both requests in S5 and the actual face in R3
   and R7. §13 says which face a letter keeps when words are laid out again. An optional ligature
   may span only letters with the same C3 paints, including color and alpha (S7). Otherwise color
   alone leaves shaping unchanged. Across size and font runs retain neighbor context. For a
   required unit spanning conflicting paints the first base supplies the unit paint.
3. Measure replacements, kerning, tracking, trailing advance changes, pen positions, fits, language
   gaps, readings and emphasis. Inside a connected Arabic join suppress C5, S7.0 and S7.1 field 5.
   Keep marks with their base. On justification, P18 auto first uses lengthened joins supported
   by the face, then spaces. Assign a generated extension to its preceding logical base in R5,
   including the increased advance. Give it no S1 bytes or extra insertion stop. Do not write
   the generated forms into the story.
4. Choose legal breaks with the actual occupied bands. Recompute line-edge shaping and gaps,
   reset line-end levels, reorder each piece visually and mirror at odd levels once. Place the
   baselines, resolve treatment transforms and curve stations, then assemble R. Check alignment
   and fitting before publishing. Keep every overset byte and its settings.
5. A treatment makes a paint piece if field 8 contains a Fill or Stroke, opacity is below 1 or order is nonzero. Apply this test separately to each application in S7.1. Other treatments supply no paint boundary. In each piece and at the root, paint immediate children in increasing signed order. A bare letter has order zero. An enclosing order positions the piece only among its own siblings. Break ties by the first targeted logical source position, preserving the outside-first nesting of equal ranges. Place a reading at its pair's first base after the base at an equal position and order. Preserve pair order and the order of components within a letter. At equal distance walk R8 from its last draw. A draw that covers some but not all of the remaining letters keeps only those. Skip draws inside zero-opacity groups. When no draw separates them, prefer the later source letter.

   Consecutive joined neighbors with identical resolved paints, including gradient mappings, paint their union once inside the same piece. Never join across a piece boundary. Split C14 at each stacked letter. Paint that letter separately, uniting it with its share of each decoration wherever the resolved paints match. Split decorations at piece boundaries and where the transform or resolved paint changes. A move, turn or scale alone permits joined paint. Hidden letters retain advance and selection but contribute no ink, decoration or silhouette.

   Apply field 8 in stored order. Contents inserts the enclosed result once. Fills and strokes use the union of the enclosed nonhidden letter coverage in final treated positions, including readings, unpainted letters and image coverage as in §9. Exclude separate decorations, emphasis marks and earlier paint widths. Leave gaps open. A Stroke before Contents gives one border behind that union. Apply the piece's opacity to the finished result once. Preserve the order and isolation in R8.

### Vertical and East Asian text

Horizontal inline is +x, ascent −y, descent +y. Vertical inline is +y, ascent +x, descent −x.
Over is toward ascent, under toward descent. Columns progress left for vertical-rl and right
for vertical-lr. Use vertical origins, metrics and substitutions. In C15 mixed follow Unicode
vertical orientation per grapheme. Without vertical forms use upright U/Tu and clockwise R/Tr,
including turned brackets as needed, centering advances in a synthesized em cell if necessary.
Turn a sideways run as a unit. Forced upright uses a cell per letter. Preserve and draw Mongolian
vertical-lr from R. Require separate composition qualification before editing Mongolian.

**Upright cells.** Remove manual S7.4 ranges from automatic matching first. In each remaining
interval find maximal runs of graphemes consisting solely of a single ASCII digit.
Exclude keycaps with selectors. With a positive P12 limit combine a whole run up to that limit.
A longer run stays sideways whole. Zero disables automatic digit matching. If pairs are enabled
combine maximal runs of exactly two exclamation or question marks, including full-width forms.
Separate suppresses both matches. Combine shapes the range horizontally, centers it and shrinks
its width only as needed to one em of the largest effective C2. Use one advance and preserve
internal carets. A style boundary cannot divide the cell. In `第1234話` with limit 2 and manual
`12`, the remaining `34` also combines. Without the mark the four stay together sideways.

**Breaks.** Use language-tailored Unicode line opportunities. P13 selects strict, normal or loose
restrictions. Keep opening punctuation off line ends and closing punctuation off line heads.
Strict Japanese also keeps small kana and the prolonged sound mark off line heads. Preserve
Chinese paired ellipses and dashes. P17 syllables permits a break between Hangul blocks including
decomposed text, never within one. In words mode try the next available piece before emergency
syllable breaks. P9 ordinary takes the longest fitting legal prefix. Even distributes lines
among legal opportunities. P10 enables language hyphenation. P14 can hang a final stop or comma
only as needed and only with ink clear of edges, insets, cuts and exclusions. A plain box has no
edge to keep clear of. P15 adjusts spacing
without distorting marks. Generate P16 only between adjacent East Asian and Latin units on the
same piece, never next to typed whitespace. Use the East Asian neighbor's C4 and C2. Japanese
24 px beside Latin 12 px thus gives 6 px by default.

**Overlong words.** In a box or area first try an intact word on a fresh line or column.
Across a split row try the next free interval first. If the word exceeds an empty measure,
take the longest positive prefix fitting that empty measure at a safe letter boundary, and
continue the rest on the next piece. Repeat before declaring overset. This emergency break
does not insert a hyphen or change S1. Ignore the ordinary prohibition on splitting a word,
including Korean words mode. Keep graphemes, connected cursive joins, required ligatures
with their marks, S7.0 partners, reading pairs, paired punctuation and upright cells intact.
Still enforce line-head and line-end punctuation restrictions. If no positive prefix fits,
advance to another available measure. If none can take the next unit, stop without consuming
it. Point lines and path windows never acquire extra lines this way.

**Annotations.** Reserve lanes before breaking. Put one C20 mark on each eligible letter or
combined group. Use the group's first base style. Skip spaces and punctuation, including
a group entirely made of punctuation. Auto is over except under for horizontal Chinese.
Use U+2022 for dot and U+FE45 for sesame. When an underline, emphasis and a reading share a
side, reserve them in that order outward from the base without overlap. The reading can span
several base cells. Center
apart readings per pair and together readings across the surviving line portion, retaining
all pair boundaries. On the unrolled path measure each reading letter’s advance midpoint from the center of the base span. Add that signed distance to the center station. Use the directed tangent there for the cell, glyphs and caret stops, offset along the normal into the reading lane. In Apart and Together, where several pairs lie wholly in one combined cell, set their readings consecutively in base source order as a separate row centered on the cell. Use their summed advance for overhang and widening. Keep each pair’s fragment, style, addresses and Run box. Stack Zhuyin beside the base with its tones. For automatic overhang allow
up to half a reading em into a clear adjacent cell, never through an edge or another annotation.
Widen the occupied advance for the remainder. A 40 px pair with a 50 px reading and no overhang
cannot fit a 45 px column. Check again after centering and at the F12 limit. Stop before that pair.

## 9. Saved result

R fixes both paint order and the silhouette used by live steps. Coordinates are frame-local
px before V17. Only mode 2 already includes the leaf steps. The [reader checks](#reader-checks)
govern admission. The writing rules below never require a reader to recompose text.

### Wire layout

R1–R10 are required once, including empty lists. R11 alone is optional with flag 1.
An empty consumed interval or draw list is a real result.

| Field | Exact payload | Meaning |
| --- | --- | --- |
| R1 consumed | Range | Starts at 0. Consumed part of S1 including invisible text and separators. The suffix is overset. |
| R2 stamp | E native/source outlines/source pixels, Str composer, Str shaper, Str Unicode version, Opt(Hash break and language data) | Exactly three strings. Each of the first two combines ID and version in one string. Empty string or absent hash means unavailable. |
| R3 actual faces | List(Blob(D), List(Tag4,H effective design coordinate), Byte synthesis, E exact/catalog/name/substitute/script fallback) | Axes and synthesis as C17 and C13. D8 selects the face. |
| R4 fragments | List(Ref, XY baseline origin, XY inline tangent, Q ascent, Q descent, U row, U region) | One fragment of a line or annotation. |
| R5 clusters | List(U R4 index, Ref, Opt(U primary R3 index), Byte bidi level, XY origin, XY advance, List(U offset, XY caret, E upstream/downstream)) | Advance is a vector, including zero. Offsets are absolute bytes in the selected string. |
| R6 outlines | List(Outline) | Curves in em. |
| R7 instances | List(U R6 index, Opt(Glyph), Opt(U R5 index), M em to frame) | Face provenance and cluster are independently optional. Singular placement is allowed. |
| R8 ink | List(Draw) | Paint back to front. Includes decorations, shapes, images and isolated groups. |
| R9 silhouette | List(CoverageRef) | Union of the named coverage. |
| R10 fit | Q positive ratio | 1 for fixed or absent F12, otherwise the selected ratio. |
| R11 hints | List(Hash, U face, List(Tag4,H axis), E family class, Opt(H x-height), List(Tag4 script)) | Absent or empty gives no suggestions. |

**Ref** is Range base, Opt(U mark, Range auxiliary). One B controls both optional members.
Base addresses S1. None selects S1, Some the secondary string of the S7 **mark**. A reading's
string concatenates its pair strings in order, without length prefixes or separators. An
empty contribution occupies the boundary after preceding contributions.

**Glyph** is U R3 index and U gid in 0…16,777,215 inclusive. Zero is a glyph index. A gid in
R7 or R8 is optional provenance even without D9. It never selects what to draw.

**Outline** is Rule, List(H x, H y, List(Segment)). Each contour starts at (x,y) and closes
implicitly. Segment is E line/cubic and one or three H coordinate pairs respectively,
absolute in em, controls before endpoint. There is at least one contour and at least one
segment per contour.

**CoverageRef** is **E kind, U index**. Kind 0 addresses R7. Kind 1 addresses the global
ordinal of an R8 opcode 1 draw. Both numbers start at 0. The kind byte is mandatory on
**every** entry in both R8 shape and R9. `00 03` selects instance 3 and `01 03` selects
image draw 3. Neither U is a V19 key, a sibling index or an index among images alone.

**Draw** is E opcode, Blob(operands). The three operand layouts are exact.

| Opcode | Operands | Playback |
| --- | --- | --- |
| 0 shape | List(CoverageRef), Blob(Paints) | Paint the coverage union once per paint, in list order. Empty coverage or no paints draws nothing. |
| 1 image | U V19 key, M image pixel edges to frame, E nearest/linear, Opt(U R5 index), Opt(Glyph) | Draw one placed image in color at this position in the sequence. Key 0 means the first V19 entry. |
| 2 group | Q opacity in [0,1], List(Draw) | Composite children over transparent, then multiply premultiplied color and alpha by opacity once. Zero suppresses the composite. |

### What the reader checks

- **Tables.** Check R1–R10 presence, layouts and numeric domains above. Check *every*
  present index against the corresponding table, including primary face, cluster, outline,
  glyph provenance, media and coverage, for native and foreign results alike. Resolve each
  image key through this Text's V19 to `capy.image/1`. Check R3 descriptors as in §5.
  Native R2 has a nonempty composer string. Do not parse its version syntax.
- **Rows.** R4 starts at row 0 when nonempty. Each following row number equals the
  preceding one or increases by one. Region never decreases or changes within a row.
  For area use a zero-based F10 region index, allowing unused regions. Otherwise use 0.
  Ascent and descent are nonnegative. Require |x·x + y·y − 1| ≤ 10⁻⁶ for the tangent, each
  operation rounded to binary64. R5 is grouped by R4 in nondecreasing index order. Empty fragments may
  be skipped. Bidi levels are 0…126. Nonempty native R1 has at least one base fragment
  and one base cluster. Foreign maps can be empty.
- **Ranges.** R4 bases lie within R1. R5 selects the same string and mark as its fragment.
  Each cluster lies within the fragment's base and, if present, auxiliary interval. Stops
  lie within the cluster's selected interval, including endpoints. Check these numerical
  containments without inferring logical order from x or y. Insertion boundaries, overlapping
  descriptions and multiple affinities at one byte are legal.
- **With readable source.** Check S1 and auxiliary bounds and scalar boundaries, mark
  membership, region applicability and R10 against F12. Only S7.5 supplies an auxiliary
  string. A Ref selecting it names the exact combined base of one or more consecutive pairs inside
  the mark. Its auxiliary range lies in the corresponding concatenated interval. A cluster
  can select a substring and still names the full base of its contributing pairs. Never
  substitute S1 length for an auxiliary length. With opaque source apply §1, keeping
  independent R checks.
- **Ink.** Check all R6 outlines and all draw operands including dormant, repeated and
  unpainted coverage. Check R8 and R9 together as below. R2 selects whether the leaf steps
  run. Unknown metadata can never change that switch. Every CoverageRef, even an unknown kind,
  carries exactly one U. Its unknown address domain has no checkable index bound.
- **Hints.** Apply the interior checks below only within a well-framed R11 extent.

### Coverage and playback

First index the complete R8 tree in **preorder** from 0, assigning every draw an ordinal,
including every group **before** its children. A List counts direct children only. End of
list takes no ordinal. Resolve image references after indexing. They can point backward,
forward, across groups and to descendants of a later group. Resolve the **placed image**
directly, never the composite of its ancestors. Neither an instance nor an image operand
can point to a shape or execute a draw. No recursive expansion is needed.

For instance coverage transform its R6 contours by its R7 M and fill with that outline's
rule. For image coverage sample the placed image's alpha with its own M and sampling, before
**any** group opacity, and take the region where it is **at least half of that image's greatest
alpha**, over all its source pixels. An image evenly faded to 40% thus keeps the outline it had
when solid. A completely clear image has no coverage. Pixel centers are at
half integers. Outside the mapped pixel edge rectangle alpha is zero. Inside, nearest takes the pixel containing the point in
half-open cells. Linear interpolates premultiplied samples bilinearly between centers,
clamping to edge texels. A collapsed placement contributes no area.

Coverage is a region with a hard edge, for outlines and images alike. The alpha of a paint, a
draw or a group never changes it. Test each outline's rule separately, then combine by union.
A repeat cannot darken a join. Fill uses that region and stroke follows its boundary, including
holes, with the selected stroke settings. Antialias the result once. Count each occurrence for
admission even when its coverage is redundant.

For example, R8 can place a shape at 0, a group at 1 and an image inside that group at 2.
The shape can stroke `[(0,0),(1,2)]` before the picture emoji is painted. This uses R7[0]
and the placed alpha of draw 2. The reference paints no image color and advances no draw
cursor. Only draw 2 paints the image. Its group opacity attenuates that color, never the
earlier border. R9 may independently select the same two operands. An empty R9 stays empty.

**Source pixels.** A finished Photoshop picture can include the bend and paints. In mode 2,
R8 replaces the entire leaf V3 output. R9 is in that same finished plane. Keep the leaf
steps dormant until an explicit edit replaces picture and stamp together with native R.
Undo restores both. Placement, enclosing group steps and occurrence effects still apply.
Mode 1 source outlines are pre-step like mode 0. Never apply an effect twice.

**Unfinished text.** One mode 2 form means the result is still waiting to be laid out: all
three R2 strings empty, no data hash, and empty R3, R6, R7, R8, R9 and R11. Provisional R4,
R5 (with no primary face) and R10 are allowed. A reader may lay out only this exact form on
open; any other empty result, including a stamped blank or one with a silhouette, is finished
and stays as saved until an explicit edit.

### What the writer supplies

- **Stamp.** Change the composer string in R2 on any change after which the same words,
  settings and fonts can produce a different R; record changed shaper, Unicode or break data
  in their own R2 members. R2 is provenance only and never triggers a new layout.
- **Faces.** Record actual names, available versions, face numbers and effective axes after
  defaults and clamping. Include D9 only for a complete file (§13). Record the primary face
  even for a space if identified. Otherwise use None. Never invent a face, axis or digest.
- **Fragments.** Emit in logical composition order. Gaps and annotation lines share their
  base row and region. A fresh pen chunk gets a fragment on the current row unless a new
  line begins. A relative move alone creates none. Use the directed tangent at the first
  cluster station or (1,0) on an empty curved line.
- **Clusters.** Record visual order along positive inline or increasing station. Origins
  are low-station cell starts. Advances point along that direction regardless of bidi parity.
  These are placed cells after spacing, fit and pen positions, before visual treatments.
  Caret positions include treatments. At odd levels the logical start is at the far end.
  Order stops visually. Upstream belongs to the preceding logical unit, downstream to the
  following one. Keep both positions and affinities at bidi boundaries. Preserve the
  selected affinity during editing. Up and Down follow the line in vertical text. Empty
  lines and generated ink can use insertion boundaries.
- **Completeness.** Native maps cover consumed text including spaces, reading units and
  insertion positions. Link selectable letter instances and images to clusters. Decoration
  can lack a cluster. Foreign results can omit unavailable maps. These distinctions cannot
  be recovered from shape counts or a particular reader's fonts.
- **Outlines.** Divide font coordinates by units per em and flip y once. Convert a quadratic
  p,q,r to cubic controls p + ⅔(q−p), r + ⅔(q−r) before rounding to H. For baked geometry
  one local px can represent one em with the corresponding R7 placement. Put glyph offsets
  and treatments in R7 and R8. Deduplicate and rebind as in §11.
- **Letter coverage.** Include in R9 all visible letters, including readings, upright cells,
  unpainted letters and color glyphs. Exclude hidden letters, highlight bars, dots and rules.
  Supply separate R7 coverage for a bitmap with extra nonletter ink if necessary. Include
  undrawn R7 instances for letters with no paint. For source pixels without separate coverage
  use the captured text alpha. Never infer R9 from the R8 sequence or include all of R7 by default.
  For finished foreign outlines omit steps already baked in.

### R11 hints

A key is (D9, D8, effective axes) of an R3 row, independent of synthesis, reason and row
position. No D9 means no key. Compare raw digest, numeric face, then the sequence of
(tag, numeric H) pairs sorted by raw tag, lexicographically. Use +0 for either zero.
Family class is E unknown/serif/sans/monospace/handwriting/display/symbol/emoji. X-height
is a positive fraction of an em or None. Scripts are distinct ISO 15924 codes in ASCII
matching `[A-Z][a-z]{3}`, with no registry check. Empty means unknown coverage.

**Read.** Hints only rank suggestions. Reject no text because a hint is unusable.
If the row boundary is known, ignore a bad row including nonfinite values, a tag outside
its syntax, repeated axis or script, or a key absent from R3. Ignore all rows sharing a
duplicate key. If any U, B or count is malformed, an interior limit is exceeded or the field does
not end exactly, ignore R11 as a unit.
Retain the original R11 bytes on every unchanged R.

**Write.** Use at most one row per key. Order rows by key, axes by tag and scripts by
raw bytes. Drop unknown or unusable hints when rebuilding R. Never attach a hint by index.

## 10. Paint, steps and groups

**Text** starts with R8 as pending Contents, R9 as its silhouette and a transparent output.
**Group** composites visible children back to front after their placements. Its silhouette is
the union of their painted coverage, including their strokes and clips. A paint counts at any alpha. With V3 absent the group
only holds the children together, subject to its own placement, cut and opacity. With V3 present
use the composite as pending Contents. An ordinary Path uses V1/V2 for coverage, without Contents.

In source-pixel mode (§9) replace the whole leaf output with its finished R. Otherwise
run V3 first to last. K2 fills and K3 strokes the current silhouette, including holes, without
changing that silhouette. K6 inserts pending Contents exactly once at that point. K7 maps the
silhouette, pending Contents and everything already painted, each exactly once. Repeats and any
order are legal subject to exactly one K6 on Text and on a Group with V3. A usual authored order
is bend, strokes, Contents, perspective. A run stroke bends with the run. A stroke added after
a bend has even width in the bent plane. Apply V25 after the steps and before V17. It adds
no line and confines both output and coverage. Apply V26 once to the isolated, clipped group.
Hidden items contribute nothing. Apply the outer object transform once, then occurrence effects.

### K9 · Gradient

V27 is E linear/two-circle radial, the kind-specific coordinates, E own piece/run/whole text/item/
absolute, E pad/repeat/reflect, E sRGB/linear, invertible M, List(Q offset, Color). **Color** here
is exactly the 18 V13 value bytes without record or property headers. All components are present.
New source gradients default to own piece where available and item elsewhere, pad, sRGB, I.
Require at least two stops. Offsets in [0,1] are nondecreasing. Keep equal offsets in order,
using the last at the discontinuity. Extend the first and last colors to 0 and 1.

- Linear stores XY start, XY end, distinct. Parameter t is the projection onto the directed line
  in units of that segment. Radial stores XY center 0, Q radius 0, XY center 1, Q radius 1.
  Radii are nonnegative, circles distinct. Use the largest real t for which distance to the
  linearly interpolated center equals the linearly interpolated nonnegative radius. A point with
  no solution is transparent. If the solutions have no greatest value use 1.
- Coordinates and radii are in unit box coordinates, or px for absolute. Map gradient coordinates
  by M then map the unit square onto the chosen axis-aligned bounds (identity for absolute).
  A zero box dimension extends by 1 px toward the positive axis. Invert the combined map to
  sample. Pad clamps t, repeat takes t minus floor(t), reflect alternates direction every integer
  interval starting forward on [0,1]. Interpolate premultiplied components and alpha in encoded
  or linear sRGB as selected, after converting both stops to that space.
- Keep the same E codes for every owner. C3 accepts 0 own piece, 1 S5 run, 2 whole text,
  3 item and 4 absolute. S7.1 field 8 accepts 0, 2, 3, 4. R8 and Text V3 accept only
  3 and 4. An unavailable code never renumbers the rest. On Group and Path all relative
  codes address the current silhouette. Write 3 for that use.
- For 0, 1 and 2 use frame-axis bounds of placed advance cells before visual treatments. Resolve before joining. Use the base cells of S7.1, including occupied spaces and hidden letters. For C3 use the source letter's cells for 0 and the cells whose first base belongs to the same S5 run for 1. For reading C3 use that reading letter's cells for 0 and all reading cells of its pair for 1, even in Together. Separate decorations and emphasis use their base's mapping. For S7.1 field 8 use the treatment's targeted base cells for 0. For 2 always use all consumed base cells. Adding a reading can change placement and fitting. With no cells use the pre-paint silhouette, or the unit square at the frame origin if coverage is also absent. Extend a zero side by 1 px as above.
- Let B map the unit square to the chosen box and M be the stored gradient map. In R8 bake 0 to 4 with M′ = T × B × M. For C3, T applies the letter's complete visual treatment stack. For field 8, T applies that treatment and its enclosing treatments, excluding its descendants. Apply each transform once, inner first. With a collapsed T use B × M for the collapsed coverage. Bake 1 and 2 to 4 with M′ = B × M. Keep 4 unchanged and 3 live. In R8, 3 uses all R9 bounds after treatments, independent of the current draw. In a live step it uses the current silhouette after preceding maps. A reader never needs R4, R5 or a font to sample a saved gradient.

### K7 · Mapping steps

V21 starts with one E followed immediately by the selected payload. All parameters are required.
Use binary64 geometry throughout. Each step consumes the plane left by its predecessor, including
the coordinates of paints already applied. A missing step is identity.

| Op | Payload and meaning |
| --- | --- |
| 0 affine | Invertible M. |
| 1 bend | E style, B vertical, Q bend b, Q horizontal distortion hd, Q vertical distortion vd, Rect A. Each amount in [−1,1]. Vertical is independent of S8. |
| 2 perspective | Rect P, XY destinations of its top left, top right, bottom right, bottom left corners, in order. Use the unique homography. Require a strictly convex quadrilateral of the same orientation. |
| 3 grid | Rect source, List(Q u), List(Q v), List(XY destination controls). Each list of breaks has at least two entries and increases strictly from 0 to 1 inclusive. For m by n intervals store (3m+1)(3n+1) absolute controls in row-major order, x fastest. |
| 4 | Reserved for mapping along a path. No current payload. |

Normalize source x,y within the rectangle. On interval (i,j) rescale each parameter to that
interval's unit range. Use the 4 × 4 control block starting at column 3i, row 3j. Shared edges
occur once. Evaluate the tensor product with basis ((1−t)³, 3t(1−t)², 3t²(1−t), t³).
Extend the first or last patch polynomial beyond the grid for overhangs.

**Picture letters.** No step deforms an R8 image. Let M place it and
p₀ = M(width/2, height/2), transparent margins included, J₀ = I. For each following active
map or placement f in drawing order, enclosing items included, pᵢ = f(pᵢ₋₁) and
Jᵢ = Df(pᵢ₋₁)·Jᵢ₋₁ with the exact derivative, at a grid break the one of the higher
interval. Draw each point q of the image once at pₙ + Jₙ(M(q) − p₀) with the saved
sampling. Leave the image out when p lies beyond a horizon (w < m/64) or J has no inverse.
Its texels are not cut at a horizon. Where an image is coverage, its alpha region (§9) is
mapped and cut like any other path, also when the image itself is left out.

**Authoring planes.** A new A is the rectangle of the visible logical line bands including
spaces in that step's input plane. Use the fixed box for fixed box text and entering content
bounds for a group. On composition carry each A by the map that takes the previous of these
rectangles to the new one, each axis on its own. An A equal to the bands so stays equal to them,
and one that a file sets wider or narrower keeps its share. A result without bands to compare,
such as source pixels, is composed first with the story unchanged. When the text becomes empty or
has no visible bands, keep that step's last A, and fit it to the bands of the next words. With no
previous A use the available logical bounds, or the insertion point if
there are none. Extend each zero side by 1 px toward its positive axis. An empty point
at (4,7) with no bounds thus starts at (4,7,1,1). Keep A on placement and subsequent
step edits. Initialize P from the fixed box or entering bounds, expanding zero sides the
same way. P, its corners and the grid stay fixed on recomposition. A new preset bend is
unavailable directly on a path frame. This is an authoring restriction only.

**Folds.** Bend and grid are forward maps. A reversal, self-intersection, zero derivative,
flat edge or completely collapsed patch is legal. Include amounts −1 and +1. Never require
a global inverse, a simple boundary or a determinant sign test for these two operations.

1. A step maps filled regions. Take the region a path fills under its own rule, holes
   included, and map its contours point by point, closing edges too. Map the curve itself
   through patch boundaries and overhangs. Merely mapping its Bézier controls gives a
   different curve. A place is inside when the sources that land on it, counted +1 where
   the map keeps the orientation and −1 where it turns it over, do not add up to zero.
   The next step starts from the region this one leaves. Each path of a union goes
   through all following steps by itself: every glyph instance, every expanded stroke,
   every image region. The results are joined once, after the last step. A cut before a
   step cuts each path. A stroke around joined letters is one path, expanded before
   mapping. A later stroke uses the mapped silhouette in the new plane.
2. For a prior gradient use the last covering source sample in **source row order**.
   Of the points in the step's input plane that land on this sample, prefer greatest y,
   then greatest x. This is per painted operation, before any placement of the enclosing
   item. Use only the gradient's painted source domain, subject to the mapped contour
   fill above. Ignore collapsed regions with no area. A transparent winner stays
   transparent. With no covering hit the result is transparent. Sample the original
   premultiplied value once. A gradient applied after the map samples directly in the
   new plane.
3. A forward triangle mesh uses common source rows, top to bottom, then cells left to
   right. Split top left to bottom right, upper-right triangle first. Include both
   orientations. A zero-area triangle contributes no sample. Interpolate the source
   position, replacing the earlier hit in a temporary sample for that operation. Never
   alpha-blend competing hits. Shared edges count once. Refine crossing cells until the
   source order is resolved or compare the interpolated (y,x) at the sample. Patch
   dispatch, mesh density and GPU submission order cannot choose a different branch.
   Composite each resolved operation once in its original drawing and isolation order.

For example, take two equal patches mapping the unit square to
(2 min(x,1−x), y + x/8) over a gradient painted on two side-by-side halves [0,½] and
[½,1]. At (0.5,0.58) the two gradient samples come from (0.25,0.54875) and
(0.75,0.48625). The **left** sample wins because its y is greater. One coarse triangle
row or finishing the entire right patch last would give the wrong sample. With no
y shift the right sample wins the tie. With both samples half opaque the winning alpha
is ½, never ¾.

Apply this rule anew at each step, in its own input plane. A fold cannot change the order
of R8 draws or cause a second insertion of Contents. Even a V3 with just one grid and no
paints requires K6. Both [grid, Contents] and [Contents, grid] map the contents once.

1.2 makes no grid with its own tools. It keeps and writes one that a file brought. Where
a step folds over a gradient, 1.2 finds the winning sample only approximately, and the
color there can depend on the zoom. The rule above is the right picture. A version that
follows it exactly needs no new data.

**Perspective.** Normalize the homogeneous denominator w to 1 at P's top left. The four
successive corner turns must be strictly of the source orientation. Require a unique
nonsingular map with w > 0 on P. Let m be the least w at P's four corners. Only the half plane
**w ≥ m/64** is drawn. Clip every directed contour to it before mapping, closing along its edge
with the same winding, including strokes, pending contents, cuts and the silhouette. A later
stroke follows that edge. The clip belongs to playback: P, the saved contours and the carets in
R stay whole, so removing the step brings everything back. An editor shows the crop while the
corners move. An import that needs the cropped part keeps its finished picture. A gradient
is transparent outside. A caret outside takes
the nearest point of the half plane. Words that reach past the horizon stay in S, compose and
save as usual. For P from x = 0 to 50 and w = 1 − x/100, m is ½ and drawing ends at
x = 99.21875. Finite inputs whose required playback exceeds numerical support use §1.

### Bend equations

Source for these equations is PhotoCraft, `crates/geom/src/warp.rs`, `preset_grid` and its
circular helpers. Copyright (c) 2026 ArtCraft Team and the PhotoCraft contributors.
Licensed under MIT or Apache-2.0. Include PhotoCraft's notice and the chosen license in credits.

Use one bicubic patch. Start control (i,j), i,j = 0…3, at (u,v) = (i/3,j/3). Set h to height
over width of A. For a vertical bend first invert h and exchange hd and vd. The following
operations use this working orientation. Unmentioned coordinates retain their initial values.

For circular constructions with |b| below 10⁻⁹ use straight rows. Otherwise let θ = |b|π/2,
r = 1/(2 sin θ), k = 4 tan(θ/2)/3, s = −sign(b). Recompute these for a negated argument.

- **Edge(y,b)** leaves endpoints (0,y),(1,y). Its inner controls have x = kr cos θ and
  1−kr cos θ respectively, both at y + s kr sin θ/h.
- **Arc(b)** at row v uses radius d = r + h(1−v) for positive b, r + hv otherwise.
  Center height c = h + r cos θ for positive b, −r cos θ otherwise.
  Let p(a) = (½ + d sin a, (c + s d cos a)/h) and t(a) = (cos a, −s sin a/h).
  The row is p(−θ), p(−θ) + kd t(−θ), p(θ) − kd t(θ), p(θ).

A blend interpolates corresponding controls from top to bottom by v. Inner indices are 1,2.
For inner controls let dx = 2i−3 and dy = 2j−3.

| Style | Change before distortion |
| --- | --- |
| 0 None | All three amounts must be zero. |
| 1 Arc | Use Arc(b). |
| 2 Arc Lower | Blend straight top and Edge(1,−b). |
| 3 Arc Upper | Blend Edge(0,b) and straight bottom. |
| 4 Arch | Use Edge(v,b) on each row. |
| 5 Bulge | Blend Edge(0,b) and Edge(1,−b). |
| 6 Shell Lower | Copy row 3 and both endpoints of row 2 from Arc(−b). |
| 7 Shell Upper | Copy row 0 and both endpoints of row 1 from Arc(b). |
| 8 Flag | Add −2b, +2b to y in columns 1,2 respectively. |
| 9 Wave | In inner rows add +4b/3, −4b/3 to y in columns 1,2. |
| 10 Fish | Add (4v−2)b and its negative to y in columns 1,2. |
| 11 Rise | Add 2b to y in columns 0,1. |
| 12 Fisheye | Add (dx,dy)·2b/3 to the inner four. |
| 13 Inflate, 14 Squeeze | With a = +1 for Inflate, −1 for Squeeze, move inner top and bottom controls outward in y by b/3, inner left and right controls outward in x by ab/3. Add (a·dx,dy)·b/9 to the inner four. |
| 15 Twist | In order (1,1),(2,1),(1,2),(2,2) move by the absolute bend amount in directions +x,+y,−y,−x for nonnegative b, +y,−x,+x,−y otherwise. |

Compute the displacements of the top and bottom rows scaled about their respective endpoint
midpoints by 1−vd and 1+vd. Add their linear interpolation by v to every control in that column.
Then scale each column about its new endpoint midpoint by 1 + hd(2u−1). For a vertical bend
transpose the grid and exchange x and y in every control. Map back from the unit square to A.

## 11. Edits, splits, merges and transfer

For a scalar, tuple or flag edit replace the named value and preserve every other authored
field, including values equal to defaults and settings inactive in the current writing mode.
For variant changes replace the complete variant tuple. Changing F1 removes fields inapplicable
to the new kind, keeps shared applicable fields and requires all new geometry. Changing S8
keeps dormant marks. Splitting an item tree preserves child order and effective placement.
A group merge retains separate stories and steps. Never flatten isolation, clips or bends
implicitly.

An edit is one transaction. Keep the old graph for undo. Validate the new graph and all its
limits before publishing. A failed operation leaves the prior drawing and counters intact.
Equality of resource bytes never implies that two texts edit together.

### Editing source

Apply a replacement to its original half-open byte interval. Use an explicit edit range, never
a text comparison to guess which of two equal letters survived. Keep untouched bytes, their
styles, paragraph rows and marks. Shift later boundaries by inserted minus removed bytes.
An insertion at a span edge is outside it unless the editing operation explicitly includes it.
Inside a surviving span include new text subject to the exceptions below. Trim deleted ends,
discard empty marks and retire fully replaced marks. Preserve previous outside-first order on
ties. On splitting a mark keep the identity on its first surviving piece and allocate fresh
identities for later pieces.

| Data | Split, replace, join and paste |
| --- | --- |
| S1, S5, C, D | Split runs at edit boundaries. New text uses the explicit typing style, otherwise the first letter it replaces, then the preceding run in that paragraph, then following run, then S6 insertion style. A selected line break of a blank line uses its S6 insertion style. A rich paste carries all selected effective styles. Rebuild lengths and merge adjacent equal styles only where the boundary has no effect. Style edits split and replace only the selected range, preserving all other fields including inactive ones. |
| S4, S6, P | An inserted LF splits the paragraph, inheriting its P and the typing C for the new row unless a complete pasted paragraph supplies its own. A paragraph left empty takes the typing C, and restyling a range restyles the insertion C of its empty paragraphs. Deleting an LF joins onto the first paragraph with its P and insertion C. Keep the final empty row. A partial pasted paragraph joining host text takes host P. |
| S8, F, V3–V6, V17, V19, V22 | Stay with the destination frame on a text-range paste or merge. A new independent split frame copies source settings and rebinds dependencies. Snapshot a growth operand to avoid a second growth claim. A whole-item copy keeps every field and its own effective placement. |
| S7.0 | Keep only if both original partners still exist and are adjacent. An inserted combining mark attached to the left partner grows its length and seam. Recompute both boundaries for a surviving pair. An intervening letter, hard break or loss of either partner removes the pair. |
| S7.1 | Inherit treatment inside a surviving range. A trailing advance stays once at its new trailing edge. If split across independent stories give it only to the part retaining that edge. Remove a replacement when its letter changes or ceases to be one unit. Do not split a required ligature for isolation. Preserve inner order and reject conflicting nesting. |
| S7.2 | Position stays on its original first scalar. Remove when that anchor is deleted. No duplicate reset when only the suffix is copied. |
| S7.3 | Retain the target length for a surviving edited scope. Drop a fit straddling an inserted hard break. Copy a fit only with its full scope. On an independent split drop a straddling fit from both halves. |
| S7.4 | Keep separate adjacent marks. Grow with internal edits. A hard break inserted inside removes the mark. Copy only a complete group. |
| S7.5 | Keep whole pairs and their strings. An insertion between pairs splits the mark, leaving inserted text bare. Editing within a pair clears that pair's reading, recalculates its base length and preserves other pairs. Remove a deleted pair. A new hard break divides the mark and stays outside the pairs. |
| S9 | Keep with its story, never lower on deletion. A new independent story starts a fresh namespace. A whole duplicate can keep its source marks and counter. Range paste always allocates fresh marks from the destination. |
| R1–R11 | Rebuild affected results and every dependent index together. A split or merge of independent stories composes new results. Never concatenate old draw tables or transplant an unverified slice. |

For a replacement spanning several reading pairs retain untouched pairs, clear the reading on
each surviving touched fragment and leave replacement bytes outside them. Within one pair the
new bytes belong to its cleared base unless the whole base was replaced. Split around hard
breaks. Discard an empty fragment, never create a zero-length base. Editing the reading string
alone leaves the base partition unchanged. Copying part of a pair copies that part as plain
base text. A selection inside a reading copies its selected string as plain text. Copy complete
pairs with their styles and rebase the auxiliary offsets.

For `東京` encoded in six bytes, pairs (3,`とう`),(3,`きょう`) give 京 base [3,6) and reading
[6,15) under one mark. Copying 京 alone gives (3,`きょう`), a fresh mark and [0,3), [0,9).
Inserting a letter between the pairs preserves both readings in separate marks. Replacing 日
in the single pair (6,`きょう`) for `今日` clears the reading on the changed pair.

A range copy uses intersections for treatments, retains complete pairs, groups and fits only,
and carries a pen only with its anchor. Leave a clipped replacement out and copy a trailing
advance only if that trailing edge is included. For a cut, build the copy first and apply the
ordinary deletion rules to the source. Rebase S1 and all
selected ranges, preserving the order of surviving rows. When merging independent stories,
insert source text as a rich paste at the requested boundary. Do not synthesize a separator.
A link, cut, foreign picture or effect that cannot be preserved by a requested split or merge
requires explicit conversion or refusal. Never silently drop settled source.

### Rebuilding and writing

For editable Text, recompose for changes to words, metrics, ranges, writing, frame or dependent geometry.
A paint-only change can reuse valid shapes and maps, replacing the affected draws and coverage.
Changing only placement or live steps reuses S, F and R unless it changes the space of a region or an
exclusion (below) or the source-pixel exception applies. A settled Text always keeps S, F and R, even when
relative placement or a linked path changes (§1). Refresh the object picture after visible changes (§12).

For editable Text with regions or exclusions an R stays valid only while the space for its words is the
same. This check comes before any reuse for placement or live steps. Resolve each linked and owned
operand before and after the edit: its outline or part, fill rule and every cut that constrains it,
testing group cuts by mapping frame points forward as in §7, also through a shared fold. Compare
targets, parts, rules and the structure of cuts exactly.

- Equal matrices from path to frame need equal geometry, and unchanged geometry needs an equal
  matrix up to floating point error. A move of one side, however small, is a difference.
- When both changed, take T = (new path to frame)⁻¹ · (old path to frame). Every new anchor point must
  be T applied to the old point, and every new handle offset (§3) the linear part of T applied to the
  old offset, within half a storage step (1/512 px) in each of the path's own axes. The allowance
  never grows with the distance from the origin or with the other axis.
- Rounding can add up over many moves of Text and target together. That is accepted, and the next
  layout uses the outline as stored.

Any other difference needs a new R in the same edit, or the edit is refused.

Moving, turning, flipping or resizing a balloon, its words or their group never needs a font and never
changes one. When the words can't be laid out for the new shape with the faces R records, keep the
glyphs, faces and maps of R under a new resource and make the move, also when a stand-in is available.
When the edit fixes the size of a grown body, R10 of that copy is 1. The next edit of the text lays it
out.

Preserve unchanged resources exactly. For newly encoded **known** source use the following order.

1. Write mandatory values. Omit an optional value equal to its stated default only when presence
   has no independent meaning. Omit empty optional lists unless empty has meaning. Keep fixed
   leading, an explicit path end, manual pair, pen reset, empty C3, explicit feature or axis,
   P11 choice, P16 zero and any other authored override. Never turn a specified 0 into auto.
   Keep the unit of an authored nonzero length. Omit a zero offset with a zero default
   only when its unit has no effect. Keep an explicit F4 zero fraction because absent F4
   compares as px. Preserve F5 zero in either unit. C7 auto, F5 auto and S7.5 inherited
   style omit the field entirely.
2. Visit paragraphs in order, each P, insertion C and S5 runs including its LF. Then visit S7
   in stored order, including replacement D and **every S7.5 field 3 C**, also in overset.
   Visit D on first use by C. Intern equal canonical D, C and P values on first encounter.
   Rewrite all indices as a unit and retain distinct mark identities. Merge adjacent equal S5
   rows except where the boundary anchors a run-relative K9 in C3. Two equal
   gradients that restart at the seam must still restart there after an unrelated edit.
3. Intern R3 on first use by R5, then R7, then R8 images in preorder. Visit R8 shapes
   in preorder, taking instance references in list order. Order R7 by that first use,
   then by remaining R9 use, then remaining source order. Intern R6 by first R7 use.
   Preserve distinct placements and repeated uses. After finalizing the draw tree, bind
   every image by draw identity to its new **global preorder ordinal**. Rebind every index
   into a reordered table. Rebuild both R8 and R9 references, preserving kinds. A new group
   can shift every later image even when no image moved. Recompute R11 by key. Write V19 and V22 on first use in S, F, R
   field and list order, sharing identical resolved targets within each table. Change
   corresponding keys together. If reusing an unchanged resource keep every table
   position on which it depends. Append new bindings as necessary.
4. Accept explicit defaults, unused or duplicate internable values and mergeable runs in valid
   input. Validate them before any normalization. Never normalize an untouched or opaque table to
   implement a move, duplicate or save. Preserve original descriptors and bytes wherever reused.

### Identity, ownership and copying

- **Resources.** A portable resource ID names one immutable resource including its type, bytes
  and descriptor. Keep the same resource owner, including for anchor bytes, across duplicates,
  unchanged chunks, history, package, recovery and transfer. New bytes get a fresh ID. Intern by
  identity consistently on load. Never give one ID to independent owners or mutate a shared table.
- **Slots.** Keep every slot while the object exists, including unused and unknown targets.
  A slot belongs to its object. Keep slots named by settled Text fixed (§1).
  Rebind another slot in a new object state only when the changed binding
  is its sole user and all possible references are understood. Otherwise append and change
  just the intended references. Old states and aliases retain their original targets.
- **Items.** K1, K5 and K8 share one nonzero ID namespace per vector object. Allocate sequentially
  from `next_item` above all existing and reserved IDs. Never wrap or reuse a deleted identity.
  Undo restores the earlier state. Keep the counter even with no items when the anchored object
  survives. Clearing a plain slotless layer by replacing the object starts a fresh namespace.
- **Whole objects.** A copy of a whole object gets a fresh object identity and keeps its item IDs,
  `next_item`, slots and links as they are, so a locked object can be copied without being read.
- **Resources from another drawing**, image tiles included. Keep an incoming resource ID when neither
  the drawing nor its history uses it. When one does, type, descriptor and encoding must match, and the bytes must be
  known to be equal without reading a file: the same stored range of the same file, equal bytes in
  memory, or for image tiles equal SHA-256 of pixel format and stored bytes. Length and CRC32 alone
  prove nothing. Otherwise give the incoming resource one fresh ID
  in every place that names it, its slot positions and bytes unchanged.
- **Copies of items.** A new object can share immutable resources. For items that enter an existing
  object, allocate fresh item IDs. Copy the source slot bindings with the selection,
  resolve all targets, import the closure and remap IDs and slots together. Preserve table
  positions exactly, rebinding V15/V16, each V19 slot and each V22 item ID **in place**, including
  unused entries. Never store the source slot number in the destination without proving
  that binding. Validate the result before installing it. A copy that would leave a settled
  link behind brings the linked items and required assembly or is refused. An opaque object travels as a whole with its closure.
- **Detaching.** These operations require editable Text. For settled Text use §1 and the
  whole-copy rule above. Before cutting, deleting or copying one side of a known link, replace the
  affected operand with the resolved owned snapshot (including rule, applicable cuts and
  frame transform). Key 0 keeps tails. A body key excludes them. The snapshot is the space that
  layout used: for a region operand on a `burst`, `cloud` or `wavy` body its smooth core, for an
  exclusion the full outline, in both cases only the part inside the clip of its path. When that
  differs from the drawn outline, keep the glyphs, faces and maps of R under a new resource. Leave
  out an exclusion that lies outside its clip, and refuse the edit for a region operand that does.
  A Q affine keeps a coordinate
  such as ⅓ without rounding the path grid. Freeze current growth before unlinking the last
  growth target, set fixed fit and R10 = 1. When separating bodies remove connecting tails
  and regenerate the remaining shapes, reflowing all affected texts in the transaction.
  Removing a body preserves its regions as owned snapshots unless explicitly removed.
  Removing a region reflows the same S1. Neither action deletes words or reassigns other keys.
  For a known partial copy or deletion remove unused V22 entries whose targets will be
  absent and reindex F in the same transaction. If an
  opaque binding could still require the target, retain it or refuse the edit.
- **Conversion.** Use R and active steps even without fonts. Preserve stack position, coverage
  rules, clip, paint order and effects. Turn isolated opacity into K8 with V26, never repeat
  the opacity on overlapping paths. Check path quantization and transforms. Keep the original
  or require explicit mixed or raster conversion where curves cannot preserve pixels. Undo
  restores the source leaf and its dependencies.

### Unknown outer data

Use §1 and the vector package flag and owner rules. Until object decoding stops, check
generic framing, IDs, Slots, Items and nesting even in opaque vector records. Never parse
the Data bytes of an unknown property. Keep ignorable bytes on unchanged records. A copy-safe
field survives edits to its owner. Other ignorable fields drop only if their own record's
required properties change.
A path edit leaves V23 alone unless the picture grid J changes. Preserve K11 while it owns
retained fields. Unreadable ignorable V5, V6 and V14 payloads retain their package treatment
as opaque values. A malformed enclosing property is still invalid.

For item transfer across objects the package drops unknown outer Items and Nested properties
and unknown outer paint records, and unknown Slots properties unless tables are shared. If that would
invalidate a protected link or lose required or settled data, transfer the entire object or
refuse the operation. These drops never extend into reused S, F or R, including an
ignorable property inside an R8 paint. Preserve the entire original local extent and
rebind only the outer tables.

Give an existing character a new function only with an explicit mark or field. Otherwise a newer composer could reinterpret old text when it lays it out again. A skippable shared list that must survive edits stands alone, is copy-safe and names no layer. A live list that must name layers needs a required drawing record. Within one vector object, guard both texts against word edits and link them reciprocally through V22 to prevent deleting either alone. With only the source link, 1.2 refused deletion but allowed the target’s words to be emptied.

## 12. Older readers and the layer picture

Keep a locked object's original chunks, slots, counter and picture, even when a content
fault stopped decoding. Only whole-object placement changes Hf. For objects the writer can
play, emit both K11 and a fallback for every object needing required vocabulary beyond
revision 1, for a nonidentity outer transform W, or while retained anchor fields require K11.
Ignore K11 itself when testing for newer vocabulary. Otherwise write the plain object without
either. K11 can share a chunk with the first items. If extracted or inserted, recompute that
chunk's record count, encoded bytes, length, identity and integrity values. Never reuse a cached
length of a different stream.

J maps fallback pixel edges into object coordinates. Hf is `fallback.affine`. Both are invertible.
Recover **W = Hf × inverse(J)**, exactly I when equal. Keep W outside the entire tree, including
stroke widths. Apply once for display, picking, snapping, erasing, handles, path operations,
thumbnails, paste and export. Inverse-map the visible tool shape, including unequal scales.
For a whole-object transform T use T × W. Preserve the pair untouched when unchanged. Never bake
W into stored items on open. Pasting individual items into another coordinate system incorporates
the relative outer and parent matrices into their placements or geometry. A plain baked stroke
uses the package editor's scalar width factor √|det|. Emit round-trip decimal matrices for SVG.

Capture all visible local siblings together before occurrence effects, sizing the grid from the
ink as transformed by W within the picture budget. The capture target is at most 4,096 px
per side and 8,388,608 pixels at 16 bytes per working pixel. These are writer targets. For
admission of an existing picture use package image bounds. Derive J from that actual grid. Write
Hf = W × J. A new grid J′ gives Hf′ = W × J′. A current picture uses **linear**. After a local
edit keep the last available picture and its own J marked out of date. If capture is unavailable
save the records, that picture and **nearest**. A never-captured object starts with a transparent
1 × 1 U8 sRGB picture and J = I. Discard a stale preview that would reveal removed, replaced or
hidden content and use the same clear starting picture until capture succeeds. A capable reader
keeps a nearest picture and the stale mark, draws the items and replaces the picture on the next
successful capture. No UI thread waits on capture.

Capy 1.0.15 through 1.1.3 see the first unknown required K11 and show the **entire layer as a
locked picture**. For nearest this can show an earlier state or nothing. They retain the item
chunks, descriptors, slots, counter and picture. A canvas flip, rotation or resize changes Hf
alone on that object. The next capable reader recovers W from that pair, even after a one-axis
resize. A reader unable to play the object cannot recapture it. It preserves the same closure
in a save, checkpoint or transfer. On upgrade resolve private handles by portable object ID
through history, using the actual decoded object table even when an image becomes a vector or
a preserved vector uses the image table. A downgrade of private state is outside this contract.

## 13. Fonts

A drawing contains **no font program**, subset, download, embedded source document or dependency
on a platform font handle. D records the request, R3 records actual faces, R11 suggests alternatives,
and R6–R9 preserve the finished letters, including all color layers and image-backed emoji.
The drawing must display without a network connection or any of the fonts.

Resolve by D9 and D8, verified catalog entry, exact PostScript name and requested axes, then
requested families and style, then script coverage ordered by language. Try the first base's
face for an indivisible unit. Keep requested D separate from the actual R3 face.

A system can expose shaping and outlines without exposing the font file. For such a face omit
D9 even in native R3. Preserve family, available subfamily, PostScript name and version, face
index and effective axes. With no D9 there is no R11 key and no S7.1 glyph replacement. A
later name match is a substitute even if the version agrees. Never hash a partial file or
treat a platform handle as identity. Another digest also means substitution. A new digest
gets a new identity. Resolve an unavailable numeric replacement only by an explicit choice
to remove or replace it. Never assume gid equivalence.

Before recomposing, check every affected face including readings, fallbacks, replacements,
insertion styles and overset. For a style with C23 check its stand-in, not C1. No list of fallback
fonts is saved. Our writer records the actual face of every native cluster that it can identify
(R5 → R3), spaces and readings included, otherwise None. When words are laid out again:

- **Letters the painter saw keep their face.** A letter within the previous R1, or a reading over it,
  whose text and font settings did not change keeps the face recorded for its cluster. Remap the
  records through the edit by source range, and in readings by mark and by range in the reading.
- **Everything else is looked up:** new letters, letters whose font the painter changed, overset
  after R1 and its readings, S6 insertion styles, and text that was never laid out. Overset has no
  letters on the canvas, so nothing visible moves.
- **A unit that must share one face** (a letter with its marks, a required ligature, an emoji
  sequence) is looked up as a whole when any part of it changed. A font the painter just chose comes
  first, then the previous face of its base, even when only some parts are new. An optional ligature
  can split.
- **A fallback face** is shaped at C2, times the F12 ratio when the fit shrinks letters, with ratios 1,
  the features of C16 and the language C4. If the face has a `wght` axis, it takes the weight the run
  asks for, clamped to that axis: `wght` of C17, else the weight of D at C1, else 400, and at least 700
  when C13 asks for bold. R3 records its axes and synthesis. Display case is applied once, before
  looking for a face, and stays. Nothing else of C23 applies to it.

For a missing face, an unverified match, text within the previous R1 whose face is not recorded or not
certain, absent maps included, or a recorded face that is not available, keep R until the painter accepts a stand-in or the
verified original becomes available. Even then wait for an explicit edit. Linked geometry stays too, except for the
moves in §11.
The whole title can still move, stretch, bend, distort and change color through live steps.
Baked curves do not supply editable individual letters. A source-pixel leaf can take new steps
on an enclosing group.

A catalog ID (D10) names one family as this program ships it, with a fixed file for each style.
A rename, merge or split by its makers never changes what an ID means, and a family with other
letters gets its own ID. Keep each shipped name and hash available. Add a new version alongside it. Only a version with
equal widths and outlines can replace the offered default. Never reflow saved words on upgrade.

## 14. Interchange and extension

### SVG

Normalize into the story, frame, groups and paints. Keep a single story together. Split only
independently compositable pieces with no shared line, pen, fit, shaping, direction, flow or
opacity dependency. A span opacity becomes S7.1 field 10, including when a descendant also
has opacity. Resolve clips into V25, gradients into K9 and per-run properties into C. A rendered
fallback for the same flow is consumed only once.

Use [SVG 2 text positioning](https://www.w3.org/TR/SVG2/text.html) and the pen rules
in §6. For auto-wrapped text ignore per-character x, y, dx, dy and rotate, apart from
the initial x and y for an inline-size box. Do not turn fallback tspan positions into
extra line breaks. For preformatted text and text on a path use the following mapping.

1. Resolve visibility for layout, whitespace and collapsed spaces before indexing. Count addressable
   source **code points** before case conversion and bidi, excluding collapsed characters,
   display-none content, soft hyphens and bidi controls from position lists. Keep the map to
   UTF-8 bytes. In `A  B` with collapsed spaces, `x="0 10 20 30"` assigns 20 to B.
2. For each of x, y, dx, dy and rotate the nearest specified list entry wins. Parents consume
   entries through overrides. Ignore excess entries. Only rotation repeats its last value within
   scope. Bind x/y resets, dx/dy carry and text-anchor to S7.2. Convert degrees to S7.1 turns
   about the baseline start. Use each-letter for repeated rotations so a later ligature
   split keeps each pivot. Preserve chunk and shaping boundaries, using an empty pen if needed.
   A later scalar within one indivisible glyph contributes no new x, y or rotation. Carry its
   relative movement forward. A relative offset alone does not split a ligature.
3. Apply nested textLength and lengthAdjust as S7.3 inner first. Use V17 for overall placement,
   F3–F7 for an owned textPath, a box for inline-size and F10/F11 for shape-inside, subtraction,
   padding and margins. Preserve actual hard breaks only. Do not create new paragraphs from
   positioned soft lines. Map textPath side right to F6 reverse (mask 0x01), leaving the
   flip mask 0x02 clear. Measure startOffset from the directed start. A percentage uses the full length.
   When the chunk anchors at the low station set F4 to the offset. At the high station set F5
   to that offset. For center use a symmetric window about the anchor if equivalent. Preserve
   px versus fractions. On the path an inline x (vertical y) resets the distance before
   adding startOffset. Ignore absolute y (vertical x), retain both relative offsets and
   apply the directed tangent and normal of §6. Export the corresponding anchor station,
   never an unconditional F4.
   Use shapes if a window or out-of-range placement cannot match.
4. Export in reading order with the requested family first and a common fallback after it.
   Use real textPath references, positioned tspan elements per line piece and inline-size and
   shape-inside for supporting consumers. Use shapes on request or where SVG cannot convey the
   result. Report which items became shapes and any lost flow or overset. Require a qualified
   image representation or report failure when outlines alone cannot reproduce the ink.

### Photoshop PSD and PSB

Map TySh and PointBase into V17 and BoxBounds into F2. Convert UTF-16 Editor.Text and run
lengths using a boundary map. Remove only a verified terminal sentinel CR. Match Txt2 by
TextIndex **and** story. Sizes and lengths are already document pixels at any resolution. Divide
thousandths of em by 1,000. Map font requests, sizes, leading, tracking, language, caps, synthesis, features,
fill and stroke order to D and C, and alignment and indents to P. Preserve explicit `calt` zero.
Bind manual kerning to the actual source seam. Convert warp percentages by dividing by 100.
Keep the base paint separate from layer effects and layer opacity. Show matching source pixels
until the first edit (§9). If no picture exists use qualified composition or identify the
unrenderable layer on import.

Write live type from the first text release. Regenerate TySh, EngineData and the matching global
Txt2 inventory together, a matching lfx2 stroke when used, and Capy's own rendered pixels beside
them. BaselineDirection 1 is upright, 2 sideways, 3 upright group. Verify 3 independently of
PhotoCraft's reading of it as 1. For right-to-left settings, digit style and lengthened joins
write the resolved result without inventing keys. Keep text live and name losses on retyping
for readings, emphasis, moved letters, perspective, grid bends, multiple outlines and balloon
areas. Replace live text by pixels only when one bend passes through words and other art together.
Check structure with `psd-tools` and edit, save and reopen with PhotoCraft.

### Other mappings and reserved routes

For other importers keep only equivalent editable values. Illustrator point, area, path and
per-letter treatment use F and S7. Krita flow uses SVG rules with computed source units. Clip
Studio readings and upright groups use S7.5 and S7.4 when decoded, preserving visibility on PSD
transfer. XCF painted text keeps the modified pixels until explicit recomposition. Affinity
frame backgrounds can be sibling paths. Preserve U+2028. When a mapping is unqualified retain
authoritative outlines or pixels and report the limitation.

Inline pictures, configurable tab stops, lists, drop caps and columns extend S or F with
settled playback. Per-letter bends, word and line treatments and disjoint shared pivots
require new span vocabulary. Picture and pattern paints need new paint kinds. Named styles use a style list resource, range bindings
and explicit local overrides checked against the resolved C/P values. Pages and their grouping
live outside the vector object.

## 15. Worked bytes

The following four blocks are complete decoded values, in hexadecimal. Whitespace separates
bytes. The resources have no wrapper here. The source is one ASCII A in family A with a dormant
manual upright group. A foreign outlines result supplies a small triangular letter without
source maps. This lets a reader test ink without looking up a font.

**S · 52 bytes.** S1 has one byte 41. D1 contains one one-byte family name, making D five bytes
and S2 seven. The only C uses D index 0. The P row has zero bytes. One run consumes the one
source byte. S6 is (0,0). S7 contains mark 1, kind 4, range [0,1), three-byte Set (field 1,
combine). Horizontal S8 is omitted and S9 is 2. Attribute sizes including headers are
3 + 9 + 7 + 5 + 6 + 6 + 12 + 4.

```hex
20 01 41
40 07 01 05 20 03 01 01 41
60 05 01 03 20 01 00
80 01 02 01 00
a0 01 03 01 01 00
c0 01 03 01 00 00
e0 01 09 01 01 04 00 01 03 20 01 00
a0 02 01 02
```

**F · 21 bytes.** F1 box is three bytes. F2 has a two-byte header and two little-endian Q
values, width 16 and height 32. Fixed, start aligned, no exclusions.

```hex
20 01 01
40 10 00 00 00 00 00 00 30 40 00 00 00 00 00 00 40 40
```

**R · 167 bytes.** Consume [0,1). Stamp 1 has three empty strings and no hash. R3, R4 and
R5 are empty. R6 has one nonzero contour from (0,0) through (1,0) and (0,1), then closes.
Its value costs 1 + 1 + 1 + 8 + 1 + 2×9 = 30. R7 has one instance, no glyph or cluster,
and I, costing 4 + 48 = 52. In R8 the encoded black V13 costs 3 + 18 = 21 bytes. K4 costs
24, V7 costs 27, K2 costs 30. One tagged instance list and a length-prefixed Fill cost
3 + 1 + 30 = 34 operand bytes. Count, opcode and length make 37. R9 selects the same
instance 0. R10 is 1. Attribute sizes are 4 + 7 + 3 + 4 + 4 + 33 + 55 + 40 + 6 + 11.

```hex
20 02 00 01
40 05 01 00 00 00 00
60 01 00
80 01 01 00
a0 01 01 00
c0 01 1e 01 00 01 00 00 00 00 00 00 00 00 02
00 00 00 80 3f 00 00 00 00
00 00 00 00 00 00 00 80 3f
e0 01 34 01 00 00 00
00 00 00 00 00 00 f0 3f 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 f0 3f
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
80 02 25 01 00 22 01 00 00 1e 20 00 1b ec 01 18 40 00 15 a0 03 12
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 80 3f
a0 02 03 01 00 00
c0 02 08 00 00 00 00 00 00 f0 3f
```

**K5 · 35 bytes.** Item 1 has 32 bytes of properties. The two Slots values hold 0 and 1
for S and R. V18 carries the same F. This single item still needs the object's leading K11
and picture. They are outside the record.

```hex
50 01 20 e8 03 01 00 88 04 01 01 c0 04 15
20 01 01
40 10 00 00 00 00 00 00 30 40 00 00 00 00 00 00 40 40
```

**C with C23 · 57 bytes.** Style for Lato 100 px (S2 index 0) drawn as Carlito (S2 index 1)
at size ratio 1.12, width ratio 1.0, axis `wght` 500, feature `kern` 1, synthesis 0, shaping
language `en-us`, display case absent. Attribute sizes including headers are 3 + 10 + 44.

```hex
20 01 00
40 08 00 00 00 00 00 00 59 40
e0 05 29 01 ec 51 b8 1e 85 eb f1 3f 00 00 00 00 00 00 f0 3f
01 77 67 68 74 00 00 fa 43 01 6b 65 72 6e 01 00 01 05 65 6e 2d 75 73 00
```

## 16. Release checks

Before any public build writes text, qualify the codec, validator, composer and flat drawing for
the entire vocabulary, including vertical text, readings and color glyphs. Pin bytes for every
field, span and variant. Test empty, omitted, explicit zero, explicit default, each limit and
one over, malformed inputs and unknowns at every depth. Pair each reader check in §1 with
a case and expected outcome. Vary field and discovery order, including an opaque extension
after a bad private address. Compare shared and remapped image and instance coverage across
groups. Exercise competing samples, winding cancellation, flattened boundaries, several
patches, empty text and a perspective horizon between vertices.
Exercise settled copy, movement, duplication, cross-document paste, missing faces, unedited
resave, undo, recovery and transfer. Save, edit and reopen ten representative drawings. Include
real interchange files for each claimed mapping. Open the layer picture in 1.0.15 and 1.1.3,
resize on one axis in 1.1.3, save, recover editable placement and compare after another reopen.
