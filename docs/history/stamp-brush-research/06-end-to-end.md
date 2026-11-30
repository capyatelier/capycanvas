# End to end: getting, keeping and moving brushes

[Stamp brushes: research and design](../stamp-brush-research.md)

This stream follows a brush from download to backup. It draws on the four apps'
manuals and support pages, about 55 forum threads and bug reports (Adobe
Community, Clip Studio ASK and TIPS, Krita Artists, the KDE tracker), brush
sellers' support pages, and Capy's own saved-state code. Reddit could not be read,
so the evidence leans on official forums.

## What Capy does today

- Built-in brushes are presets with fixed numeric IDs. Your changes are stored
  per brush as numeric overrides by setting name in the workspace's tool memory
  (`ToolMemory::overrides` in
  [`tools.rs`](../../../crates/layer-ui/src/tools.rs)). Settings you didn't change
  follow the installed build's defaults.
- There are no user-made or imported brushes yet.
- Drawings store pixels and authored material state, not stroke recipes
  ([package contract](../../reference/capy-package.md)), so a drawing never
  depends on a brush and opens anywhere.
- Palettes already import other apps' files. Their rules carry over to brushes:
  the reader is chosen from the file's contents, files and ZIP expansion are
  bounded, parsing runs off the UI thread, a failed import changes nothing, the
  message line counts what changed, and clashing names get a number
  ([palettes](../../ui/color-palettes.md#import-and-export)).
- Command search already finds brushes and brush sets
  ([command search](../../ui/command-search.md)).

## Where painters trip up

Ranked by how often and how badly it comes up.

| # | Tripping point | Seen in | What Capy does |
| --- | --- | --- | --- |
| 1 | Brushes lost after an update, reinstall or new device | Photoshop keeps presets per version; Procreate 5.4's move to Files left brushes missing; Clip Studio's cloud skips store downloads; a Krita bundle re-export kept one brush | Own and imported brushes live in the workspace store, which is backed up, version-copied before another version writes, and never deleted automatically. Export Brushes… can include every set in one file, with images, for a new device. |
| 2 | Imported brush "looks nothing like the original" | Every app; sellers say only basic brushes survive between apps | The stamp model covers the features real files use ([brush files](02-brush-files.md)), and each brush's About lists what was approximated |
| 3 | Can't get back to how the brush was | Photoshop loses unsaved changes and leaks locked settings between brushes; Clip Studio's reset returns to the last saved default; Krita's reload has failed repeatedly | Each setting resets to the author's default on its own, Reset All returns to the as-imported or as-shipped brush, and changes are stored per brush, so they can't leak |
| 4 | Silent partial imports | Fresco imported 21 of 25 brushes without saying which; Krita imports only tips from old ABR files | The message line counts imported, approximated and skipped brushes, and names skipped ones with the reason |
| 5 | Large packs are hard to find and organize | Fresco can't reorder imported sets; Photoshop's tip list has no search; Clip Studio imports into whichever group is selected | A pack becomes its own Tool Set in the pack's order, shown and selected at once; command search finds brushes by name; sets reorder and delete like any other |
| 6 | The vendor changes default brushes | Clip Studio 1.10.10 rewrote 21 defaults; a Procreate update reset default and some custom brushes; Photoshop removed a brush collection | See [built-in defaults](#built-in-defaults) |
| 7 | Lag with large tips and textures | Clip Studio advises tips of 500 px or less; Krita stalls about 0.3 s at stroke start with a 2048 px texture | Tip and texture images are prepared when the brush is selected, off the UI thread, so a stroke never waits for them; the engine targets the tier sizes ([GPU design](03-gpu-design.md)) |
| 8 | Pressure feels wrong | Faint marks at ordinary pressure; Krita users stack driver, app and brush curves | Capy's app-wide curve runs first and the brush's own curve after it. Another app's app-wide curve isn't part of its brush files, so nothing stacks twice. Importer tests check that each reference brush leaves a visible mark at half pressure. |
| 9 | Size and resolution surprises | Krita renders tall tips 16–32× too large; Clip Studio pixelates small tips at large sizes; Procreate sizes are relative | Size is the tip's longer side and the aspect is kept; magnified tips are filtered smoothly; Procreate and Clip Studio sizes convert as in [brush files](02-brush-files.md) |
| 10 | Beading or lines after import | Photoshop spacing conventions; spacing that can't be turned off | Spacing converters per app, and the stroke preview is drawn by the real engine |
| 11 | Where a brush came from and what you may do with it | Sellers limit brushes to one app or forbid redistribution; buyers ask about commercial use | Author name, picture, signature and licence text stay in About and travel with Duplicate and Export. Capy doesn't decrypt store content. |
| 12 | Tip polarity | Procreate reads shape and grain by brightness, other apps by transparency | Importers convert every tip to coverage |

## Getting brushes in

- **Files.** `.sut`, `.sutg`, `.brush`, `.brushset`, `.brushlibrary`, `.abr`,
  `.kpp`, `.bundle`, and ZIP files holding any of them (sellers' downloads often
  arrive as ZIPs). The reader is chosen from the contents, not the extension.
- **Ways in, on every host.** Import Brushes… in the Tool Set's + menu, File ›
  Import, dropping files on the window or the brush list, and the system's open
  and share flows (Files and share sheet on iPad, Open with and share on Android).
  Several files at once are fine.
- **Where they land.** A pack becomes a Tool Set named after the pack, in its own
  order; its folders become sets named "Pack › Folder". A single brush goes to an
  Imported set, created when needed. The first imported brush is selected, so the
  result is visible at once.
- **No duplicates.** Import never overwrites. Each imported brush keeps the
  content hash of its source; importing identical content again adds nothing and
  selects the brushes already there. A changed brush with a clashing name gets a
  number, as palettes do.
- **The report.** One message line: how many brushes came in, how many look
  slightly different, and which were skipped and why ("Krita Deform brushes aren't
  supported"). Each brush's About lists its approximated and unsupported settings.
- **Off the UI thread.** Parsing, image decoding, mipmaps and stroke previews run
  on workers; the list shows the new brushes at once and fills in previews as they
  finish.

## Keeping brushes

- **The library.** Own and imported brushes become library records in the
  workspace store: a stable ID that is never reused, name, set, the author's
  default, your changes, the Tool panel's chosen settings, source (Capy, a file
  and its hash, or you), the import report and author details. Tip and texture
  images are stored once by content, as imported papers are.
- **IDs.** Tool memory, bubble rings and overrides are keyed by 32-bit brush IDs.
  Library brushes take IDs from a reserved range above the built-in presets,
  allocated in order and never reused, so that state keeps working unchanged. An
  older build that meets an ID it doesn't offer ignores it and keeps it stored.
- **Your changes.** Built-in brushes keep today's numeric overrides. Library
  brushes need typed overrides for choices, curves and images; the existing map
  stays readable.
- **Quick settings.** Bubbles already save a per-brush list of up to six ring
  settings in the workspace
  ([tool bubbles](../../ui/tool-bubbles.md)). The eye toggles in Brush Settings edit
  that same list instead of adding a second one: the Tool panel shows all of it
  after Size, Strength and Smoothing, and a bubble shows its first six. The saved
  ring entry stays where it is.
- **Older and newer builds.** A build that reads a library from a newer build
  keeps the fields it doesn't understand, drops only the brushes it can't read
  while leaving them stored, and opens a brush whose content can't be read with a
  round fallback tip. Merged saves keep unchanged unreadable fields, as they do
  today.
- **Deleting.** Built-in brushes are hidden, not deleted, and Show Hidden Brushes
  brings them back one by one. Deleting your own or imported brushes and sets can
  be undone; there is no reset that removes every brush.
- **Rename** changes only the name; it never discards changes.

### Built-in defaults

Painters expect the brushes they tuned never to change under them. Today every
setting you didn't change follows the installed build's default, so improving a
built-in brush changes everyone's strokes with it.

**Recommendation, for the owner to decide:** once a built-in brush has shipped,
its look stays fixed. A better version ships as a new brush beside it in the same
set, and existing workspaces keep the old one. Bug fixes that restore the intended
look are not changes of look.

## Moving brushes

- **Export.** A brush, a set, several selected brushes, or every set, as one Capy
  brush file that holds the settings, tip and texture images, preview and author
  details. Importing it restores the same sets in the same order.
- **New device.** Export every set, then import the file on the other device.
  There is no cloud sync.
- **Source files.** Keeping each imported file's bytes, stored once by hash, would
  let a later importer convert a brush again without asking the painter to find
  the file. It costs the pack's size again in storage. This is open for the owner
  to decide.

## Hosts, windows and access

- **Web storage.** Brush images count against the browser's storage quota. An
  import that doesn't fit is refused with that reason and leaves the library
  unchanged, and a failed write never blocks pen input.
- **Two windows.** Saves merge per brush and per setting, as overrides do today,
  so two windows editing different brushes never undo each other; the later
  change to the same setting wins.
- **Access.** Input glyphs, the add-dynamics button and changed dots have
  accessible names ("Pen pressure", "Changed, default 60%"), and every action in
  the row and brush menus is reachable from the keyboard.

## Previews and search

- Brush lists show stroke previews drawn by the real engine. Imported brushes get
  theirs at import, on a worker.
- Search in Brush Settings matches other apps' setting names in every language,
  so each Fluent catalog carries the synonyms that painters there use, such as
  Clip Studio's Japanese names.
