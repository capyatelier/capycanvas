# Text

[Editor internals](README.md)

This guide introduces how Capy Canvas stores, lays out and edits text, for people
and agents who will work on it. It then gives the rules every change must keep and
the reviewed design for each function that may be added later.

The [text format](../development/text-format-spec.md) is the byte-level contract. It
owns field numbers, reader outcomes, limits and composition rules, and § below refers
to it. The format is released and frozen: a later version may add to it, but nothing
in it changes. It was checked control by control against professional typesetting,
comic lettering and motion programs, and every function found fits as an addition.

| Need | Section |
| --- | --- |
| Understand | [The idea](#the-idea) · [One text, step by step](#one-text-step-by-step) · [Data model](#data-model) · [Terms](#terms) |
| Work on it | [From an edit to the canvas](#from-an-edit-to-the-canvas) · [How the composer works](#how-the-composer-works) · [Where the code is](#where-the-code-is) · [Invariants](#invariants) |
| Extend it | [What 1.2 does with later additions](#what-12-does-with-later-additions) · [Adding a function](#adding-a-function) · [Reviewed designs](#reviewed-designs) · [Decisions](#decisions) |

## The idea

A text is one item in a vector layer. It keeps two things side by side: what the
painter asked for, and the finished picture of it.

```text
   Story: the words and their look ──┐
                                     ├── composer ──► Result: the finished letters ──► canvas
   Frame: the room they flow into ───┘
         only when the text is edited                 every time the text is drawn
```

- The **story** and **frame** are the source. Only an edit changes them.
- The **result** is saved with them. Opening a drawing draws the result, so a text
  looks the same on a device without its font, and in every later version.
- **Steps** such as an outline or a bend are applied to the result, and then the
  **placement** puts it in the layer.

## One text, step by step

This text says `Go!` with a large red exclamation mark that is slightly turned, and
`東京` centered below it with its reading above. It stands in a box of 200 × 200 px.

### The words

`Story.text` is one string with a line break between paragraphs. Addresses are byte
offsets into it, so `東` and `京` take three bytes each. A line break belongs to the
paragraph it ends.

```text
letters      G    o    !    ⏎    東         京
bytes        0    1    2    3    4 5 6      7 8 9
runs         style 0   1    style 0 ────────────►      (2 bytes, 0) (1 byte, 1) (7 bytes, 0)
paragraphs   row 0 ───────►      row 1 ─────────►      row 0 is 0..4, row 1 is 4..10
treatment              2..3
reading                          4..10 ─────────►      東 とう, 京 きょう
```

### The look

Styles are stored in tables. Runs and paragraph rows point into them by position.

| Part of the story | Value |
| --- | --- |
| `fonts` | 0: Adwaita Sans |
| `chars` | 0: font 0, 40 px · 1: font 0, 60 px, red fill |
| `paragraphs` | 0: defaults · 1: centered |
| `runs` | 2 bytes of style 0, 1 byte of style 1, 7 bytes of style 0 |
| `para_rows` | One row per paragraph: its paragraph style and an insertion style. The insertion style is used when typing into an empty paragraph, and always for em lengths and language rules of the paragraph. |

A setting that isn't stored has its default. Style 0 stores no color, and black is
the default for letters.

### The spans

A run says how letters look. A **span** does something to one stretch of them, and
carries data of its own. This text has two.

| Mark | Range | Kind | Data |
| --- | --- | --- | --- |
| 1 | 2..3 | Treatment | Turn by 0.25 rad around the center |
| 2 | 4..10 | Reading | Pairs: 3 bytes `とう`, 3 bytes `きょう` |

The **mark** names the span within its story. The next span gets 3, even if 1 and 2 are
deleted.

A reading span has a string of its own, made by joining its readings. Letters of
readings are addressed there: `とう` is bytes 0..6 of mark 2 and `きょう` is 6..15.

### The result

The composer turns story and frame into this result. Positions are in pixels of the
frame, with y pointing down.

| Part of the result | Value |
| --- | --- |
| `consumed` | Bytes 0..10: all words fit |
| `faces` | Adwaita Sans at the two optical sizes used, and Capy Sans CJK for the characters Adwaita Sans doesn't have. The story still asks only for Adwaita Sans. |
| `fragments` | Four: line 1, line 2, the reading of `東` and the reading of `京` |
| `clusters` | One per letter, line break and reading letter. `京` is bytes 7..10, starts at x 90 and is 60 px wide instead of 40, because its reading has three letters of 20 px. Its caret stops are at x 90 and 150. |
| `outlines`, `instances` | 9 shapes for 10 placed letters: both `う` share a shape. The instance of `!` contains its turn. |
| `ink` | What to paint, in order: `Go` in black, `!` in red, the rest in black |
| `silhouette` | All ten letters, for fills and outlines of the whole text |
| `stamp` | The composer, shaper and Unicode versions that made it |

Drawing needs only the shapes, instances and ink. The caret and selection use the
fragments and clusters. A tap where letters overlap picks the one drawn last.

### Two edits

Typing another `o` at byte 2 gives `Goo!`. The first run grows to 3 bytes and both
spans move by one byte. Their marks, data and all styles stay as they are.

Deleting `東` from the original text instead shortens the reading span to 4..7. It
keeps mark 2 and the pair of `京`. Either edit needs a new result, and all of it is one
undo step.

### The same text in code

```rust
let story = Story::plain("Go!\n東京", font, style, ParagraphStyle::default(), WritingMode::HorizontalTb)?
    .restyle_chars(2, 3, |style, _fonts| {
        style.size = Some(60.0);
        style.paint = Some(red_fill.clone());
    })?
    .restyle_paragraphs(4, 10, |paragraph| paragraph.alignment = Some(TextAlign::Center))?
    .upsert_treatment(TextRange::new(2, 1), |treatment| {
        treatment.pivot = Some(center);
        treatment.transform = Some(turn);
    })?
    .set_reading_range(4, 10, &pairs, ReadingLayout::Apart)?;

let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::box_frame(200.0, 200.0)));
let outcome = Composer::new().compose(&input, &fonts, &mut Work::default());
```

A story is never changed in place. Each edit returns a new one, and refuses what the
format can't hold. The composer answers with a finished proposal, a list of fonts to
load, a choice it needs about a missing font, or a reason why it can't lay the text out.

## Data model

```text
vector layer
├── TextItem                 placement, steps, media, links, name, hidden, locked
│   ├── Story    S           the words and how they should look
│   ├── Frame    F           the point, box, path or areas they flow into
│   └── Result   R           the finished letters, their places and their paint
├── PathItem                 a shape, or a balloon with its live recipe
└── GroupItem                child items, with steps, clip and opacity
```

| Part | Holds | Never holds |
| --- | --- | --- |
| **Story** | The typed text in reading order, the style tables, runs, paragraph rows, spans, the writing mode and the next free mark | Generated hyphens, list numbers, changed capitals or layer IDs |
| **Frame** | Kind (point, box, path or area), size, curve with start and end, block alignment, sizing, regions, exclusions and how words or shape fit each other | Words or styles |
| **Result** | See [the example](#the-result) | Anything a reader has to work out before drawing |
| **Steps** | An ordered list around the finished text: fills, strokes, the contents once, and maps (affine, bend, perspective, grid) | A reference to single letters |
| **Media, links** | The pictures the text draws, and the items of the same layer that its frame uses | Items of other layers |

A text is **editable** when the reader can use its source. It is **settled** when it
can't, for example because a newer version added something to the words. A settled text
draws its saved result, keeps its source and locks its words.

A text imported from Photoshop can hold the original pixels as its result until it is
edited. They already contain the steps, which wait until the text is laid out again.

### Styles

| Style | Settings |
| --- | --- |
| Letters | Font, size, variable axes, optical size, made-up bold and italic, OpenType features · paint, joined or stacked overlaps · tracking, kerning, line height, baseline shift, width and height scale · case, superscript and subscript, digit style · underline, strikethrough, overline and their side · emphasis marks · language, orientation in vertical text · the font that stands in |
| Paragraphs | Alignment, alignment of the last line, direction · first, start and end indents, space before and after, automatic line height · line breaks, hyphenation, break rules, Korean breaks · justification, hanging stops, punctuation width, gap beside Latin · upright numbers, alignment of mixed sizes |

A length is in px, in em, or a fraction such as part of a path.

Paint exists at three levels: the letter (`CharStyle.paint`), a treated piece
(`TreatmentSpan.paints`) and the whole text (`TextItem.steps`). Each is a list in
painting order, so several outlines need no new field.

### Spans

A span's mark, kind, start and length stand outside its own data, so typing before it
moves a span of any kind.

| Kind | For | Against its own kind |
| --- | --- | --- |
| Pair | Hand kerning between two letters | One per seam |
| Treatment | Moving, turning, scaling, slanting, hiding, reordering, painting, fading or replacing letters, as one piece or each letter | Nested or apart; no treatment inside an each-letter one |
| Pen | Fixed and relative positions from SVG | One per start |
| Fit | An exact length for a stretch | Nested or apart |
| Upright | Letters combined or kept apart in vertical text | Never overlap |
| Reading | Furigana and Zhuyin as pairs of base and reading | Never overlap |

Spans of different kinds may cross.

### Balloons

A balloon is a path with a live recipe of bodies and tails beside its finished
outline. Its words are an ordinary text whose frame names a body by its key, through
the link table. Changing the shape of the body lays the words out again in the same
edit.

## Terms

| Term | Meaning |
| --- | --- |
| Letter | What a reader sees as one character, such as a letter with its accents or one emoji. It can be several bytes and code points. |
| Run | A stretch of bytes with one character style. Neighbors with equal styles stay apart only where a gradient starts again. |
| Seam | The place between two letters |
| Cluster | The smallest unit in the result with its own cell and caret stops |
| Fragment | One stretch of a line in the result. Readings have fragments of their own. |
| Cell | The room a letter takes in its line, before a treatment moves it |
| Base | The letters a reading belongs to |
| Piece | Letters painted together as one, then faded or ordered as a whole |
| Silhouette | The shape of all letters that aren't hidden, with their readings, and without lines, highlights and emphasis marks |
| Overset | Words that don't fit the frame. They stay in the story. |
| Bake | Save an outcome in the result so that a reader need not work it out |
| Stand-in | A font used because the requested one is missing. A font that only fills in missing characters is a script fallback. |

## From an edit to the canvas

1. An edit builds a new story or frame from the old one and leaves a layout job.
2. The host takes the job with `UiSession::take_text_layout` and runs it on a worker.
3. The composer finds paragraphs, directions and break opportunities, shapes the letters
   with their fonts, breaks the lines, places everything and builds the ink. It asks for
   fonts that aren't loaded yet. [How the composer works](#how-the-composer-works) has the details.
4. `UiSession::finish_text_layout` takes the reply and drops it if the text changed in
   the meantime. A commit replaces story, frame and result in one document edit, and undo
   puts all three back.

Opening, zooming, exporting and installing fonts run none of this. Moving a text doesn't
either, unless its frame uses a shape that stays behind. The one exception is a result
marked as still waiting for its first layout (§9).

## How the composer works

[§8](../development/text-format-spec.md#8-composition) and
[§13](../development/text-format-spec.md#13-fonts) say what a layout must come out as. This
section names the algorithms that get there, their constants and their cost. All of it is
CPU code, and the same words, frame and fonts give the same result on every platform.

### Letters

The Unicode algorithms for direction, letter clusters, words and line breaks run first, on
the ICU data of `parley_engine`. Punctuation, digits and marks belong to no script. They
take the script of the letter before them, else of the letter after them, else of the
paragraph's language. A pair of brackets shares one script.

HarfRust then turns each run of one font, size, direction and script into glyphs. A run gets
the letters on both sides as context, so Arabic letters still join where the color or the
size changes.

If a font has no bold or italic face, the composer makes one. Bold grows an outline by 0.014
em on each side, but by no more than a third of the gap it faces, so holes stay open. The
letter becomes 0.0275 em wider. Italic is a slant of 12°.

### Fonts

The font asked for is matched in this order. A later row counts only if no earlier one has a
font.

| | Match |
| --- | --- |
| 1 | The same file: hash and face number |
| 2 | The same catalog ID |
| 3 | The same PostScript name |
| 4 | The same family name, in the order asked |

Within a row the font that lacks the fewest requested axes wins, then the nearest slant,
width and weight, then the catalog order. The order in which a device lists its fonts never
counts. If nothing matches, `replaced_fonts` picks a bundled stand-in and stores it in the
style, so the text keeps it on a device that has the original.

A font can also lack single letters. The composer looks those up by script, a whole cluster
or joined group at a time, so an accent or joined Arabic letters never mix fonts. A font has
a letter only if its glyph draws something or the letter is one that may be empty. Emoji go
to the color emoji font unless the chosen font has them in color.

Only bundled fonts fill in for missing letters, in the order of `HELPERS` in
[`font_files.rs`](../../crates/layer-ui/src/font_files.rs) and `fallback_priority` in
[`fonts.rs`](../../crates/layer-text/src/fonts.rs). A font of the device is used only when
the text asks for it by name. This gives up letters that only the device could draw. In
return, an edit on another device finds the same font for them. A version that changes these
orders would change such letters at the next edit of an old text. It first has to pass the
recorded fonts as `ComposeInput::previous`, which the composer reads and the app leaves
empty.

### Lines

<p align="center"><img src="../assets/engine/text-lines.svg" width="880" alt="The same words broken twice. First fit fills each line and leaves a short last one. Even lines have the same number of lines, nearly equal lengths and a smaller sum of squared gaps."></p>

Every place between two letters is one of four kinds: a hard break, an allowed break, an
emergency break inside a word, or no break. The Unicode line breaks give the allowed ones.
The composer then forbids breaks after opening brackets, before closing punctuation, before
a combining mark and inside `……` and `——`. Strict Japanese also keeps small kana, `ー` and
`〜` off the start of a line. Korean breaks between words unless the paragraph asks for
syllables.

**Ordinary lines** use greedy first fit: a line ends at the last allowed break that fits.
Spaces at its end don't count. A stop or comma may hang past the edge if the line fits
without it. An emergency break is used only for a word that fits no empty line. The cost is
one pass over the letters.

**Even lines** use dynamic programming. Greedy first fit gives the number of lines, and the
breaks are then chosen to make this sum as small as possible:

```text
cost = Σ (1 − used / room)²      over all lines, the last one included
```

Among equal sums the later break wins. Unlike Knuth and Plass's paragraph breaker, this
never stretches spaces, hyphenates or changes the number of lines. The spaces stay as they
were set, and in return some lines stay shorter than others. In a balloon, lines of a single
letter are avoided as long as the words still fit. With `n` lines and `m` allowed breaks it
takes `n·m` states and at most `n·m²/2` steps, fewer in practice because a line that is too
long ends its search. A layout above 2²⁰ states or 2²² steps is refused.

**Justified lines** first lengthen the joins of Arabic letters while a longer join still
fits. The rest is shared equally among the spaces. A line without spaces shares it among the
gaps between letters that don't join. Tabs never stretch.

**Line distance** is the largest one its letters ask for, 1.2 times their size unless set.
Readings and emphasis marks get lanes of their own above or below the letters. Next to a
lane the distance grows until lanes and letters don't touch. An emphasis lane is 0.6 of the
mark's size, an underline beside a lane 0.06 em.

### East Asian text

A column asks the Unicode vertical orientation of each letter: upright letters stay upright,
the others turn as a run. The language of a letter decides where its punctuation stands:

| | Japanese | Mainland Chinese | Taiwan and Hong Kong |
| --- | --- | --- | --- |
| Stops and commas | Corner | Corner | Center |
| `！？` and `：；` | Center | Corner | Center |
| Gap beside Latin | 0.25 em | 0.125 em | 0.125 em |

A font may be drawn for another region. So the composer measures the ink of each mark and
moves it only if it clearly stands elsewhere, for a centered mark more than 0.12 em off.
Moving every mark would shift it twice in a font that has the right form.

<p align="center"><img src="../assets/engine/text-readings.svg" width="880" alt="A reading longer than its word. Half of the excess lies on each side. It reaches a little over each neighbor, and the space of the word is widened by the rest."></p>

Furigana is half the size of its word, Zhuyin three tenths of its letter. A reading longer
than its word takes half of the excess on each side. It may reach over a neighbor on the
same line by up to half a reading em and half of that neighbor, never past the end of the
line. The rest widens the word. This is settled as each line is measured, because a neighbor
on the next line has no room to give.

### Shapes and balloons

<p align="center"><img src="../assets/engine/text-shapes.svg" width="880" alt="A row in an oval takes the stretch that is open over its whole height, narrower than the oval at the baseline. Words laid out from the top end above the middle, and laid out again lower they are centered."></p>

Outlines become polygons with an error of at most 0.35 px. The shapes of one region are
joined, and cuts and shapes to flow around are taken away. A frame with several regions
fills them in turn. An equal margin is an erosion by a disk: each edge removes the strip
beside it and each inward corner a round wedge. Margins set side by side sweep a rectangle
along the outline instead. Bursts, clouds and wavy balloons give their words the smooth
ellipse inside their bumps, because a row between two spikes would be split.

A row is as high as its letters and lanes. Every part of the outline inside that height
blocks the stretch it covers, and words go into the open stretches between. No letter's cell
can cross the outline this way, which measuring the width at the baseline alone wouldn't
ensure. If taller letters come into the row, its height is measured again, up to four times.

A row starts at the normal line distance. If no word fits there, it moves down to the first
place where one does. The places tried are those just past each turning point of the
outline, and steps of a quarter of the row's height, between 1.5 and 4 px. A word is broken
only if it fits whole nowhere further on.

**Centering** has to repeat the layout, because moving the words up or down in an oval
changes how wide their rows are. Each round lays the words out again at the height that
would center the last result, for up to four rounds, and the best-centered one without lost
words is kept. If a round loses words, four halvings search between it and the last good
one. Where `n` rows sit too high and `n + 1` too low, even lines may spread over one more
row.

### Fitting

<p align="center"><img src="../assets/engine/text-fitting.svg" width="880" alt="Six steps between 0.4 and 1. Each tries the middle of the interval and keeps the half that holds the largest size at which the words fit."></p>

| Balloon setting | What changes | Range in the app | Search |
| --- | --- | --- | --- |
| Shrink | The size of the letters | 0.4 to 1 | Up to 12 halvings, to 0.1% |
| Grow | The balloon around its pin | 1 to 8 | Up to 10 halvings, to 0.2% |

Both try the unchanged size first, so a text that fits needs no search. They then bisect,
first without breaking words and only then with. Shrinking shapes the letters again at each
size, while growing shapes them once. Bisection assumes that words which fit at one size
also fit at every easier one. A hole or a narrow neck can break that, so the result always
fits but may not be the closest possible size. Lines are made even only at the size found.
If even the last size is too small, the words left over stay in the story as overset.

### Text on a path

The line is broken as in a box as long as the path. The middle of each letter's cell is then
placed at its distance along the curve and turned to the tangent there. Letters stay stiff:
they turn but don't bend. What doesn't fit is overset, by whole words where possible.

### What is kept between layouts

Each paragraph keeps its glyphs under a hash of what changes the letters themselves: words,
fonts, features, language and spans. Size, spacing and line distance aren't in it, and the
glyphs are scaled instead. So typing shapes one paragraph and dragging a size shapes none,
unless the font picks its shapes by size. What the last two layouts didn't use is dropped,
which is enough for undo and redo. Texts above 64 KiB aren't kept.

A kept result must equal a fresh one byte for byte.
`random_300_rich_edits_warm_matches_cold_byte_for_byte` and
`cached_layout_matches_fresh_across_200_sizes_and_spacing_drags` check this.
`Story::shaping_style_tables` lists every style field, so a new one doesn't compile until it
is on one side or the other.

## Where the code is

| Code | Owns |
| --- | --- |
| [`authored/text.rs`](../../crates/layer-core/src/authored/text.rs) | The types above and balloon shapes. Start reading here. |
| [`authored/text_edits.rs`](../../crates/layer-core/src/authored/text_edits.rs) | Every change to a story: replace, restyle, copy, paste, treatments, kerning and readings. |
| [`package/text_*.rs`](../../crates/layer-core/src/package) | Bytes, checks, outcomes and limits. [`vector_numbers.tsv`](../../crates/layer-core/src/package/vector_numbers.tsv) is the ledger of record and property numbers. |
| [`layer-text`](../../crates/layer-text) | The composer. It needs no window, GPU or UI: `analyze`, `shape`, `breaks`, `place`, with `treat` for treatments, `annotations` for readings and emphasis, `area` for balloons and `curve` for paths. |
| [`layer-ui/src/text_*.rs`](../../crates/layer-ui/src) | The Text tool, typing, letter adjustments, properties and the layout queue. |
| [`layer-svg/src/text`](../../crates/layer-svg/src/text), [`layer-psd/src/text`](../../crates/layer-psd/src/text) | Mapping to and from other formats. |

## Invariants

A change that breaks one of these can damage drawings people already have. The
last column names tests that cover the rule.

### Saved data

| | Rule | Tests |
| --- | --- | --- |
| 1 | **The result is the picture.** Only an edit of the words, their look, the frame or the room a linked shape gives lays a text out again. A new version, font or device never does. | `beta10_released_fixture_opens_unchanged_and_recomposes_on_edit`, `pulled_balloons_never_swap_a_font_that_is_missing_here` |
| 2 | **Absent means the documented default, forever.** Reading fills nothing in and rewrites nothing. An edit may leave out a default only where its presence means nothing: a zero set by hand is not "automatic". | `done_means_2_and_5_nothing_drifts_golden_fixtures_and_absent_zero_default` |
| 3 | **Numbers, units, enum values and defaults are permanent.** Never renumber, reuse or reinterpret one. | `all_13_drawings_independent_bytes_roundtrip` |
| 4 | **The words are only what was typed.** Case, digits, hyphens, marks and numbers that the composer makes belong to the result. A character never gains a function by itself, because old text may already contain it. | `story_random_edit_sequence_matches_simple_model_and_roundtrips`, `display_case_digits_variable_axes_and_fallback` |
| 5 | **Unknown data is never guessed.** §1 and §11 say for each kind whether it is ignored, settles the text or locks the layer, and what an edit keeps of it. A settled text keeps its source, its bindings and the items it links to. | `astra_190_outcome_cases` |
| 6 | **Story, frame and result name nothing outside themselves.** Pictures go through the media table and items through the link table. Links stay inside one layer. | `astra_190_outcome_cases`, `review5_f03_protected_v22_target_delete_or_modify_refused` |
| 7 | **Addresses are UTF-8 byte offsets on whole characters**, into the words or into the string of one reading span. | `astra_190_outcome_cases`, `story_tokyo_and_kyou_reading_examples` |
| 8 | **The font asked for and the font used are stored apart.** A missing font never rewrites a request, and a drawing contains no font files. The font that stands in for a missing one is stored in the style and stays, also where the original is installed. | `the_font_row_names_a_missing_font_and_gives_it_back_once_it_is_here`, `a_font_that_stands_in_stays_when_the_drawing_is_opened_and_edited_with_the_original_installed` |
| 9 | **Equal stories are not linked stories.** Editing a text leaves its duplicate alone. | `several_picked_texts_change_together_and_a_layer_with_paths_stays_a_vector_layer` |

### Editing

| | Rule | Tests |
| --- | --- | --- |
| 10 | **An edit changes only what it names.** Other settings survive, also those without effect in the current writing mode. Adjusting highlighted letters leaves a whole treatment that reaches past them alone. An each-letter treatment may be split, and the letters outside keep their settings. | `random_300_letter_edits_across_nine_layouts_keep_outsiders_equal_and_undo_exact` |
| 11 | **Deleting a span never frees its mark.** A pasted range gets fresh marks from the story it enters. Only undo sets the counter back. | `story_span_rows_s7_0_through_s7_4_and_mark_counter` |
| 12 | **Every span kind has its own rule** for splitting, joining, inserting and pasting (§11). | `story_span_rows_s7_0_through_s7_4_and_mark_counter`, `story_tokyo_and_kyou_reading_examples` |
| 13 | **Spans on the same letters are stored outside first.** Keep that order, and never sort them by mark. | `equal_range_treatments_keep_order_and_copy_whole_around_each` |
| 14 | **An edit is one step or nothing.** A refused edit leaves the drawing, its counters and undo as they were. | `limit_breaking_edits_preserve_object_and_counters`, `a_refused_balloon_edit_says_so_and_leaves_the_drawing_as_it_was` |

### Composition

| | Rule | Tests |
| --- | --- | --- |
| 15 | **The stamp changes with the layout.** Change `COMPOSER_STAMP` when the same words, settings and fonts can give another result. | `beta10_released_fixture_opens_unchanged_and_recomposes_on_edit` |
| 16 | **Each letter means the same treatment on every letter by itself**, also for opacity, paint and order. Letters the script joins and combined cells stay whole and follow their first base. | `each_letter_equals_per_letter_whole` |
| 17 | **A treatment is a piece of its own** when it has a fill or stroke, an opacity below 1 or an order other than 0. Order compares siblings inside the enclosing piece. Moving, turning or scaling alone splits no paint. | `fault2_nested_order_and_isolation_oracles` |
| 18 | **First and last follow the words, not the screen**, also from right to left. The gap after a letter stays between it and the next one read. Joined Arabic letters get no gap. | `fault5_first_base_and_logical_source_order`, `a_gap_stays_between_the_same_two_letters_where_a_line_runs_right_to_left` |
| 19 | **A reading follows the treatments that all letters of its pair share.** It is hidden only when all of them are. | `fault3_readings_follow_common_treatments_and_hide` |
| 20 | **Letters painted differently leave an optional ligature.** A join the script requires stays whole and takes the paint of its first base. | `a_letter_with_its_own_paint_leaves_the_ligature`, `letters_with_one_paint_or_joined_by_their_script_stay_together` |
| 21 | **The silhouette is letters only**, readings included. Underlines, highlights, dots and rules stay out of it, because outlines around the text use it. Paint opacity never changes it. | `shared_outline_nested_opacity_hidden_decorations_replacements_and_pair_kern` |
| 22 | **Centers and gradient boxes are measured on the base letters' cells** before treatments move them. A reading can widen those cells, but is not part of the box. Its own gradients use its own cells. | `fault3_a6_reading_and_base_gradient_boxes`, `fault5_first_base_and_logical_source_order` |

Composition never runs on a UI or input thread. The language of the device never
replaces the language saved with a letter. Limits on size and count are part of the
format (§4), and an edit that would exceed one is refused.

## What 1.2 does with later additions

Version 1.2 is the first one that reads text. Earlier versions show the picture saved
with the layer and lock it. For 1.2, every addition falls into one of these classes. The
class follows from where the addition is stored, so choose the place with it in mind.
**Skipped** and **Words** cost the painter least.

| Class | Where the addition sits | 1.2 shows | It can still |
| --- | --- | --- | --- |
| **Skipped** | An item property marked ignorable and copy-safe, or a stand-alone, copy-safe ancillary record | The text as saved | Edit everything. The addition survives edits to its item. Copying the item to another layer has its own rules (§11). |
| **Words** | Story or frame, or required layout data in the result that leaves the picture complete | The text as saved | Move, hide or duplicate it. The words are locked. |
| **Balloon** | The live recipe of a balloon | The saved outline and words | Move it. Words that follow the balloon are locked. Editing the path of a balloon without linked words can discard the recipe. |
| **Layer** | A required change around the text or in the saved ink, or a new kind of item | The picture saved with the layer, which can be old or empty if saving it failed | Edit all other layers |
| **Preview** | A required record of the drawing | The preview in the file, if there is one, at most 512 px per side | Copy the file, unchanged |

A new paint inside a letter style gives **Words** as long as the ink and silhouette use
forms that 1.2 knows. A new required paint in the steps or in the ink gives **Layer**.

## Adding a function

### Choose the place

| The function belongs to | Store it in |
| --- | --- |
| The look of letters, wherever they stand | A character style field |
| A whole paragraph, also after its first word is retyped | A paragraph style field |
| One stretch of words, with data of its own | A new span kind |
| An existing stretch, as one more detail | A new field of that span |
| One more answer to a question already asked | A new value of that enum |
| The room the words have | A frame field |
| Everything drawn around the finished text | A step or a property of its paint |
| Something drawn that isn't text | A new item kind |
| Pages, or a live relation between layers | A required record of the drawing |
| A note that may go stale without harm | An ignorable, copy-safe property or record |

### Rules for an addition

- **Leave the old case alone.** Absent keeps today's behaviour exactly.
- **Take the next free number.** Check the spec as well as the ledger. K10 is reserved
  for effects, V24 for the side of a stroke, V28 for linked frames, and V20 stays unused.
- **Add fields, don't stretch rows.** Existing rows, flags and lengths never change
  their layout. More data goes into a new field.
- **Bake the outcome.** Save complete ink and silhouette with the outlines, pictures and
  paints that the result already has. 1.2 then shows it right.
- **Keep one truth.** Store the resolved value where it is stored today and put its
  origin beside it, such as the name of a style. If two fields can say the same thing,
  write down which one wins, for good.
- **Mark a new meaning.** A tab, a page break or an object character does something new
  only under an explicit span or field.
- **Refer from both ends.** A relation between two texts of a layer protects the words of
  both and links them through both link tables. With one end only, 1.2 can empty the
  other. A live relation across layers needs a required record.
- **Let a shared list stand alone.** A skippable list for the drawing is ancillary and
  copy-safe and names no layer.
- **Fix the order.** Say how the addition combines with treatments, readings, bends and a
  second use of itself, before anyone can save it.
- **Save the seed.** Anything random keeps its seed, so it looks the same later.

### Before it ships

1. Add the field, its default, its range, its limit and its outcome to the
   [text format](../development/text-format-spec.md), and a new record kind or property
   to `vector_numbers.tsv`.
2. Give it a rule for typing inside it, splitting, joining, copying and pasting.
3. Open older files. Without the addition their bytes and their picture stay the same.
   Change `COMPOSER_STAMP` if their next layout can differ.
4. Open a drawing that uses it with 1.2 and check the class you promised. For Preview,
   compare the file with its copy. Otherwise edit something beside it, undo, redo, copy it
   to another drawing, save, reopen in the new version and compare the addition and the
   picture.
5. Map it to and from SVG and PSD, or report the loss.
6. Keep a drawing written by the first release that has it as a
   [released fixture](../development/testing.md#saved-data-compatibility).

## Reviewed designs

These are the agreed places for functions that don't exist yet. Names and values
are sketches. Numbers are given out when a function is built. If the code proves a
design wrong, change its row in the same commit.

The class is that of the function by itself. Where it also needs a required record of the
drawing, the drawing is **Preview**. That is so for live relations across layers, live
wrap around another layer, values that depend on pages, and a shared timeline.

### Saved today, not finished

These need no format change. The format holds them, but a control or the layout is
missing.

| Function | What is missing |
| --- | --- |
| Order of replacement fonts, OpenType features, variable axes, optical size | Controls. The name of a ready-made style of a variable font needs a field. |
| One exact glyph or a drawn shape for a letter | A picker. A glyph number needs the digest of its font file. |
| Optical kerning, kerning off | Controls. Optical is also laid out like metric kerning. |
| Line height in em, automatic line height as a factor, alignment always left or always right | Controls |
| Overline, digit style, letter orientation, combining letters by hand, vertical alignment of mixed sizes, columns from left to right | Controls |
| Line-break strictness, Korean breaks, Arabic joins or spaces only | Controls |
| Automatic hyphenation | Layout. The switch is saved without effect. |
| Soft hyphen | Drawing the hyphen. Words already break there. |
| Readings together, always over, without overhang, or with their own font and color; own emphasis characters and their side | Controls |
| Slant, hidden letters, opacity and turn point of a letter, letters stacked or joined | Controls |
| Alignment to a path, turning letters over without reversing their direction | Controls |
| Slant of a whole text, opacity and clip of a group | Controls |
| Several outlines or maps in any order, the Bézier grid, gradients in letters | Controls |
| Fixed letter positions and fitted lengths from SVG | Layout. Such texts show their saved picture and can't be retyped. |
| Mongolian | Layout |
| Find and change, spelling, counts, sorting, changing case, placeholder text, a story editor, splitting and joining texts | Tools. They save nothing new, and follow the usual rules for runs and spans. |

### Letters

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Word spacing | Character field: a length | Words | Convert a percentage to em once, when it is set. |
| Underline and strikethrough options | Character field beside the on/off mask: offset, width, pattern, paint, gap paint, skip descenders, words only | Words | Absent details keep the automatic line. |
| Highlight, box around words | Character field: paints, padding, radius, shape, join lines | Words | Not part of the silhouette. |
| No break | Character field: a flag | Words | |
| Color font palettes | Character field: palette number, light or dark, own entries | Words | Absent is the first palette. |
| Superscript, subscript and small caps metrics | Character field: size and shift; real or scaled forms | Words | |
| Size by cap height, x-height or ideograph box | Character field: the basis, for the control only. A lock to the neighbor font is a field of its own. | Words | The em size stays the one truth. |
| Marks above and below letters | Character field: offsets and paint | Words | |
| Composite fonts | Font request: parts by letter range, each with face, size, shift and scale | Words | A letter and its marks come from one font. Say which part wins when two fit. |
| Edited layers of color fonts | Character field: edits by glyph and layer | Words | Fits one exact font file. |
| Direction by hand | Character field: embed, isolate or override. Story field: direction of the whole story. | Words | Direction marks in the words already work. The binding side is a value of its own. |
| Hard edges, pixel fonts | Character field: edge mode, with the finished letters as pictures in the result | Words | Hard edges at every zoom need a new fill, class Layer. |
| Lengths in cap height, x-height, width of 0, ideograph width, line height or part of the box | New length units | Words | Points and millimeters are only shown, never saved. |

### Paragraphs and lines

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Line spacing rules | Paragraph field: exact, at least or multiple; what it measures from | Words | Absent is the rule of §7. |
| Space between equal paragraphs | Paragraph field: add, larger of the two, or none for the same style | Words | Named styles match by identity, others by equal settings. |
| Drop caps | Paragraph field: lines, letters, gap, hang, contour, character style | Words | The letters stay ordinary letters. |
| Keep options | Paragraph field: with next, with previous, first and last lines, where to start | Words | |
| Rules, shading, borders | Paragraph fields using the same fills and strokes as letters | Words | Not part of the silhouette. |
| Tabs | Paragraph field: default width and stops. Control span for indent to here and the right indent tab. | Words | Without the field a tab stays 4 em. |
| Bullets and numbering | Paragraph field: list, level, format, start, style, gap | Words | The number is drawn, never typed. A list through several texts relates them from both ends. |
| Line numbers | Paragraph field: count this one. Frame field: start, step, side, gap, style. | Words | Restarting on each page needs pages. |
| Paragraph composer | New value of the line break choice, with a field for penalties | Words | |
| Hyphenation rules | Paragraph field: word and piece lengths, limit in a row, zone, dictionary, exceptions | Words | The saved language picks the dictionary. Say what happens without one. |
| Justification limits | Paragraph field: least, wanted and most for words, letters and glyphs. A second field for lines with one word. | Words | |
| Optical margins | Paragraph field: strength | Words | Separate from hanging East Asian stops. |
| Kashida styles | New values of the justification choice | Words | A typed kashida is a letter. |
| Spaces, breaks inside words | Paragraph fields. A span where the letters change at a break. | Words | |
| Rules of single scripts | Paragraph field: script, rule, value. A span for Chinese name and book title marks. | Words | Each script needs its own tested layout. |
| Paragraph across or split into columns | Paragraph field | Words | |

### East Asian setting

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Reading details | Reading span fields: alignment, offset, overhang limit, parent spacing, lane | Words | Two readings on one word need the lane, and the overlap rule relaxed. |
| Reading on a reading | Addresses in two steps, reading first | Words | Spans address only the words today. |
| Emphasis details | Character field beside the mark: size, offset, alignment, paint | Words | |
| Own line-break sets | Paragraph field: not first, not last, hanging, pairs, order | Words | Replaces the named set. |
| Spacing tables | Paragraph field: rows by character class. Character fields for tightening and for space before and after. | Words | The table wins over punctuation width and the gap beside Latin. |
| Split-line notes (warichu) | New span: lines, size, gap, alignment | Words | |
| Several letters in one cell, or spread over cells | New span: cells, rows. Upright span field for the offset. | Words | |
| Character grid | Frame field, the same one as the baseline grid | Words | |
| Sideways lines | New writing modes | Words | |

### Frames and paths

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Columns | Frame field: number, gutter, balance, rule. Result: the column of a fragment. | Words | Areas already flow through regions in order. |
| Inset, first baseline, limit of vertical justification, ignore wrap | One frame field each | Words | |
| Auto width, both ways or in proportion | New sizing values, with a frame field for limits and the fixed point | Words | Today's automatic size grows the height, or the width in vertical text. The saved size stays the last real size. |
| Baseline grid | Frame field: start and step. Paragraph field: which lines follow it. | Words | The frame saves the values it used. |
| Linked frames | The frames share one story. Frame field: chain, previous and next as places in the link table, and a writing mode of its own. Each frame has its own result, whose consumed range may start later. | Words | All frames of a chain lie in one layer. Joining, splitting and reordering is one edit. Copying one frame detaches it. |
| Text wrap | Frame field: side, four distances, jump. Around another layer the frame keeps a copy of the outline. | Words | Following that layer by itself needs a required record. |
| Look of the box | Frame fields: paints, edges and corners; hide, show or shorten what doesn't fit; leave the box out of print | Words | Not part of the silhouette. An ellipsis appears only in the result. |
| Path options | Frame fields: link to a live path beside the stored copy, effect, spacing, further lines, several parts | Words | Before the path is deleted, dissolve the link and keep the copy. 1.2 refuses to delete it. |

### Treatments, bends and effects

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Bend or distort single letters | Treatment field: maps, applied before its transform | Words | The order inside one treatment is fixed: bend, transform, paint. |
| Each word, line or paragraph | New treatment units | Words | Say what one piece is when a word breaks over two lines. |
| Change along the words, random amounts | Treatment field: curve, first and last values, jitter, seed | Words | It changes the drawn letter, not the line breaks. |
| Freely chosen letters, own order of steps, echo, shake, speed lines | Story list of letter programs: ranges or a rule, unit, steps | Words | Refuse two overlapping groups that are both faded as one piece. |
| Blend mode of a letter | Treatment field, baked into the ink | Words | Blending single letters with other layers needs a common owner for both, or a flattened picture. |
| Shadow, glow, bevel, blur | Effect step (K10) in the steps | Layer | Around one letter, bake the effect into the result. Then it is Words. |
| 3D, envelopes, pins, rough edges, offset path | New map kinds in the steps | Layer | Letters in front of and behind other objects need one common step on the group. |
| Blend mode of a whole text, isolated and knockout groups | Required item property | Layer | |

### Paint

These give **Words** inside a letter style and **Layer** around a text or on a path,
except where noted.

| Function | Design | Mind |
| --- | --- | --- |
| Dashes, stroke side, width profile, brush along an outline, gradient along or across it | Properties of the stroke record | Paths already have width profiles. An inside or outside stroke that stays even after a bend is worked out after the bend. |
| Picture and pattern fills | New paint kind. In letters it names a place in the media table, around the text a picture of the layer. | A paint placed before a bend follows the bend. |
| Conic, diamond, mesh and freeform gradients, dithering | New gradient kinds and a gradient field | |
| CMYK, spot colors, overprint | Properties beside the RGB color, and on fills and strokes | RGB stays the color on screen. |
| Live letters that clip other art | New required relation between the text and a group | Always Layer. Converting to paths already works for letters made of outlines. |

### Named styles

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Character and paragraph styles | Style field: a 128-bit style key, version and which settings were changed by hand. The definitions are one ancillary, copy-safe record. | Words | Every run keeps its resolved values. A change in a parent style gives its children a new version too. A paste stays linked only if key and version match, and otherwise keeps its look. |
| Nested, line and pattern styles | Rules in the style record, outcomes in the runs | Words | For line styles, find the letters in a first layout and keep them for the second. |
| Frame, table and cell styles | The same field on frames | Words | A table is a new item kind, so its cells are Layer. |
| Themes | Character field: which place of the theme a value follows | Words | |

### Long texts

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| Footnotes, endnotes, side notes | New span on the reference letter with a story of its own. Result: places inside children. | Words | Numbering by page needs pages. |
| Page numbers, dates, variables, data merge | Field span: source and format. The result keeps the value it shows. The data is a skippable table of the drawing. | Words | A text that shows several values, one per page, needs a result for each. |
| Links, bookmarks, index entries, cross-references | Anchor span. A list of points for targets in empty paragraphs. | Words | A reference into another text marks both. |
| Pictures and objects in the line | Object span on one object character. A picture is media of the text. For a live object the frame ties the span's mark to a place in the link table. | Words | The text keeps room for a live object and the layer draws it, once. Drawing it inside the effects of the text gives Layer. |
| Comments, tracked changes, conditions | One span kind each; a story list of people | Words | Deleted words stay in the file until a clean copy is saved. |
| Column, frame and page breaks | Control span on the character | Words | |
| Formulas | New span: language, source, display. Outlines in the result. | Words | Promise a fixed set of commands, not free TeX macros. |
| Tables | New item kind with rows, columns and one text per cell. In running words, an object span. | Layer | Say which rows stand in which linked frame. |
| Pages, spreads, masters, contents, index, floating pictures, print sheets | Required record: canvases in an order | Preview | Text knows nothing about pages. Contents and index are ordinary texts made from marks. |
| Books | One story holds 4 MiB of words and readings together. Later a second story resource in chapters. | Layer | Every edit copies the changed story. |

### Comics, motion and exchange

| Function | Design | Class | Mind |
| --- | --- | --- | --- |
| More balloon shapes and tails | New body and tail kinds, each with its own settings | Balloon | A tail over another balloon needs its own place in the drawing order. |
| Speaker, line number | Anchor span | Words | |
| Reading order, translations tied to their original | Required record naming the texts. Each language is an ordinary text. | Preview | A skippable list is lost when one of its layers is deleted. |
| Scroll comics longer than one canvas | Required record: panels and gaps | Preview | |
| Animated letters | New span: values over time. The result is the opening frame. | Words | Motion that changes line breaks lays out every moment. A shared timeline needs a required record. |
| Alternate text | Item property, ignorable and copy-safe | Skipped | It can be out of date after an older reader changed the words. |
| Headings, actual text for export | Role span | Words | |
| Font files in the drawing | Item property naming font resources, ignorable and copy-safe | Skipped | Not planned. A subset has another digest than its font. A text copied alone to another layer loses the file. |
| PDF, InDesign, Illustrator, Affinity, Clip Studio, Word, EPUB | Mapping onto story, frame and spans | None | Selectable words in a PDF need a map from glyphs back to characters. Words opened from a PDF are a guess. |

## Decisions

| Question | Decision | Reason |
| --- | --- | --- |
| May an older reader skip unknown data inside the words? | No. It locks the words. | It would have to carry data it doesn't understand through every split, join and paste. A later version can add such a class; readers from before it still lock. |
| Is there a record that owns one story across layers? | No. A chain of frames lies in one layer; anything wider is a required record. | Older readers show a preview and leave the file unharmed. |
| Do shared styles need an owner in the drawing? | No. The list stands alone and each run keeps its values. | An older reader keeps the list, unused styles included. |
| Is a font saved with the drawing? | No. Requests, names and digests are. | Capy ships its own library, and the result shows without a font. |
| Does opening a drawing improve an old layout? | No. | The same drawing must look the same in every version. |
