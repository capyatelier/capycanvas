# Settings and persistence

[Technical documentation](../README.md) · [Workspace and UI](README.md)

Preferences describe how the app behaves; workspace state describes the panel
arrangement; a project describes the drawing. They have separate storage models
so changing one does not silently modify another.

## Shared preference definitions

[`settings.rs`](../../crates/layer-ui/src/settings.rs) defines the versioned
`Settings` value, defaults, preference pages, field types, validation and
platform-specific availability. The frontend renders these definitions rather
than maintaining its own copy of allowed values or defaults.

The pages cover appearance, color and layers, touch, pen and mouse, quick menus,
keyboard shortcuts and application information. A preference row can describe a choice,
number, toggle or text field, together with its current value, enabled state and
reset action. Theme colors use the shared
[palette transformation](theme-colors.md); numeric controls use the same
[parsing and stepping policy](numeric-controls.md) as tool panels.

In phone pages, Back moves from a shortcut category to its list, then to the
Preferences list, with one Back button at each step.
Dropdown values without icons keep short values whole on one line. Longer
values can shorten in narrow rows while their title and subtitle wrap.
Popup options remain left-aligned.
At narrow widths, shortcut filters reflow and About values wrap within their
rows; links remain clickable.
Short About values stay whole, and wrapped links preserve their URL text.
Every read-only About value ends in a Copy button; pressing it copies the value and
shows a check for a moment.

An accepted preference edit applies immediately and requests persistence.
**Language** updates the running session, including open dialogs, search results,
validation errors and shortcut recording. It preserves the drawing and unfinished
edits. System follows the operating system's preferred languages. The picker
offers only complete, reviewed catalogs, using each language's native name.
Restoring a language unavailable in this build keeps the System default.

Preference pages, rows, choices, resets and search results use the session's
shared localization context. Search normalizes Unicode compatibility forms and
matches translated labels as well as canonical English labels. Closing
a settings dialog dismisses the view; it is not a second Apply operation.
Dependent fields are enabled or disabled by shared rules, so different clients
cannot disagree about whether a setting is valid.

Custom base and accent color editors slide open when Custom is selected. A
collapsed editor occupies no space; the accent editor's 12-pixel top gap opens
and closes with the field.

About ends with a read-only two-column row, Inspired by / Nagu, after Source
code. Application license shows its value without a description.

**Cursor shape** and **Brush outline**, in Input's Pointer group, are shared
settings for canvas tools. Cursor shape picks the marker at the pointer:
Automatic, None, Cross, Triangle, Dot, Single-pixel dot, Sight or Tool.
Automatic shows Tool for a mouse, trackpad or screenless pen and None for a
screen pen or finger. Single-pixel markers occupy one physical display pixel at
any host scale. Dot is a tiny cross. Cross, Dot, and Sight use dark strokes
with a light surround; Sight also has a center dot. Their silhouettes match the
shared dropdown icons.

Tool shows the active tool's shared icon with its working point at the pointer:
the pen nib, brush bristles or eraser edge. Geometric shapes use their center.
It follows the selected medium, selection tool and figure or gradient shape, and shows the
Eraser when erasing. Tool icons stay the same screen size
while zooming and have dark silhouettes with a light surround on either theme.
Tools that don't paint show their icon when the marker is Tool, and Cross
otherwise.

Brush outline draws the resolved brush-tip outline, with its shape and
dynamics, for brush tools and the selection brush. Always shows it while
hovering and painting. Hide while painting shows it while hovering and hides
it during a painting contact, except for tools that change paint already on
the canvas: the Eraser, transparent color, a pen's eraser end, Blend, Liquify,
Clone, Heal and Spot Heal. Never hides it everywhere. Neither setting hides the
marker during contact. Reset selects Automatic and Hide while painting;
upgrading keeps a painter's earlier marker and outline instead.

A mouse pointer never disappears: on a mouse, trackpad or screenless pen, None
shows Sight whenever no outline is visible. A screen pen or finger shows
nothing in that case. Fingers are screen pointers and mice are not. A pen the
client reports as screenless is screenless: Linux reads the tablet's evdev
indirect-pointer property and Windows reads the native pen device type. Other
pens are screen pens on phones and tablets. On desktops, macOS and Web pens are
screenless, because those clients cannot tell a pen display from a screenless
tablet, while Linux and Windows keep pens they cannot classify as screen pens.
This only changes cursor presentation: screenless pens retain pen input
behavior.
The shared Rust cursor model and GPU presenter apply this behavior on every client.

**Use Pass Through for new groups**, in the Color page's Layers group, is off by
default, so empty new groups use Normal. On, new groups use
[Pass Through](../internals/documents.md#groups-and-pass-through). Grouping existing
layers also uses Pass Through when their blend modes or standalone adjustments
need the existing backdrop. The preference affects only groups made afterwards.

**[Pen pressure](pen-pressure.md)** appears in Input's Pen response group, above
Stroke prediction. **Adjust…** closes Preferences and opens a floating
calibration utility so painters can test the curve on the canvas. Apply saves
the preview; Cancel and Close discard it. **[Pen tilt](pen-tilt.md)** follows, with a per-pen response curve and direction correction in the same utility.

**Finger tool**, in the Touch page's Fingers group on touch platforms (all but macOS),
offers Auto (default), Draw, Object, Hand, Eraser, Lasso, Blend and Off (saved
values `auto`, `on`, `object`, `move_canvas`, `eraser`, `lasso`, `blend`, `off`;
unknown values read as `auto`). Auto draws on phones and tablets until a pen
first draws, and resolves to Object after that and on desktops. Object lets one
finger tap and drag any visible unlocked text, balloon, shape, path, image or
ruler line (checking the current layer first and respecting **Select on all
layers**) while the pen, toolbar, sliders, Tool Set and hovering cursor keep
the painter's tool and layer, and works on handles and open text without drawing
or moving whole paint layers. A one-finger tap on empty canvas in Object mode
acts like a tap with the Object tool, clearing the selected object, points,
letter or ruler across object tools without drawing, creating guides or moving
paint layers. Hand pans with one finger the way the Hand tool
does. Eraser, Lasso and Blend borrow those tools with their own brush and
settings via the held-action stack without flashing the toolbar or sliders, and
behave as Object while something waiting for an answer or Hand/Zoom/Rotate is
active. Off blocks single-finger changes to the drawing, selection, objects and
open text while keeping gestures, color-picker holds and navigation tools. Linux
and Windows are desktops regardless of window size. The Finger tool tile (first
in Paint's top bar on every touch platform, or from Add Tools…; command and page
IDs stay `OneFingerDrag`) and the finger icon in the phone layout's ☰ menu sheet
open the same eight choices, then **More Touch Settings…**, which opens the
Touch page. Pen detection persists across windows and restarts; hover, refused
drawing and cancelled held contacts do not count.
Swap Sides in the ☰ menu sheet's bottom icon strip saves
`phone_swap_sides` per installation. Existing preferences retain their values
when these fields are absent.

**Palm rejection**, in the Touch page below Fingers on touch platforms, uses the pen's hover and contact position to ignore touches inside a hand-shaped zone behind the tip ([its shape](../internals/gestures.md#pen-and-palm)). The zone lasts while the pen hovers or draws, and after that only until the palm it caught lifts, so every touch there works as soon as the pen is away. Touches already down when the pen arrives are cancelled: in-zone ones on the pen's first hover or landing, out-of-zone ones only when it lands, except for fingers holding live adjustments. A canvas pan, zoom or rotation is undone when every touch that made it ended in a cancel rather than a lift, including touches the system cancels as palms; out-of-zone touches cancelled by the pen landing keep their movement. Outside the zone, a finger that lands while the pen hovers does what it always does, on the canvas and on every control; while the pen touches the screen, a new touch outside the zone can drag an enabled [live adjustment](drag-and-reorder.md#contact-matrix). **Ignore fingers on buttons and panels** (off by default) blocks all finger hits on chrome once a pen has been seen, while keeping Preferences and its entry points reachable by finger; **Drawing hand** chooses Auto (from pen tilt past 10°), Left or Right.

## Keyboard shortcuts

[`shortcuts.rs`](../../crates/layer-ui/src/shortcuts.rs) associates key chords with
typed editor actions. Shared code handles defaults, user overrides and conflicts.
A shortcut invokes the same command as a toolbar or menu item.
Tool Set row tooltips resolve their variant's command, including tool-family keys
and user overrides, so they show the same shortcut as the command.
Settings store user chords and modifier maps. Generated shortcut definitions are
runtime values; hosts receive the shortcut page and row views.

The host translates native keyboard events and preserves normal widget behavior.
Typing in a text field must not accidentally trigger a canvas shortcut. Platform
modifiers and reserved OS interactions also need native testing.
Nested shortcut sheets own their keys except during recording, when shared Rust
captures the chord. Escape cancels recording first; the next Escape closes the
sheet through its native dismissal.

Each binding has a scope: Application, Canvas, Gallery, or specific tool
categories. Canvas and tool scopes apply only while no chrome control such as a
divider owns keyboard focus. Gallery keys (open, back, new folder, rename,
delete, select all) never overlap the canvas; the gallery grid resolves them
with `Settings::gallery_key` against the focused tile, while arrows, Home, End,
Page Up/Down, Enter, Space and Escape stay fixed grid navigation. Recording a chord that another action already uses anywhere its
scope overlaps is a conflict; Reassign moves the chord. At runtime a chord runs
the most specific binding that is enabled, so a disabled one lets the next run:
Delete and Backspace delete the selected guide with the Ruler and Move tools,
and otherwise clear the selected pixels. Defaults and presets share a chord
across scopes only in such deliberate layers. An explicitly saved
binding suppresses a newer default on the same chord in an overlapping scope, so
upgrades never shadow existing choices.

Tool, brush and mode keys work on tap and while held: a tap switches, and holding
the key while drawing returns to the previous tool or mode on release. Modes are
Paint with transparency and the view and ruler toggles such as Snap to rulers.
Relative step bindings use the setting's own numeric step and bounds and repeat
while held. Brush opacity and hardness shortcuts step by 10%, and brush size
steps through the brush size presets instead, so each press changes it by a
similar proportion at any size.

The shortcuts page lists categories, with one search line that also accepts a
pressed chord, a tool filter and an All actions / With shortcuts / Customized
filter. A single ASCII character matches keys; other characters search action names. The editor is one
sheet: the action's keys, Add Shortcut with inline recording, and reset. Actions
that share a name, such as the Eraser tool and the Eraser brush, describe which
is which.
Shortcuts use the Latin key on the same physical key for non-ASCII characters when available; ASCII characters keep their own keys.

## Zoom and canvas navigation

Zoom Tool Settings contain the labeled Click and Drag radio bars and the
Center on click text checkbox. Click chooses In or Out. Drag combines smooth
Left/right and Up/down zoom, Area zoom and Click only in one four-choice bar.
Rightward or upward smooth dragging zooms in. Their shared `ZoomToolSettings` are
saved in the application preferences and apply across drawings, workspaces and
temporary Zoom use. Center on click moves the clicked point to the center of the
view during click zoom. Wheel, pinch and smooth dragging keep their anchors.

Pen & Mouse ends with Navigation, below Pen buttons where available, containing
Mouse wheel (Pan/Zoom) and the scroll pan and zoom speeds. Pointer contains only
cursor appearance. The Touch page's Navigation group contains Rotate with two
fingers and the pinch switches. The rotation switch applies to touch and
trackpad gestures; it preserves panning, pinch zoom and the Rotate tool.
The footer's zoom and rotation menu contains the saved Snap rotation preference;
see [canvas navigation](shared-ui.md#drawing-and-navigation) for its behavior.
Ctrl-wheel still zooms and Shift-wheel pans
horizontally. Choosing a shortcut style sets the mouse wheel choice when it still
matches the previous style's default (Zoom for Krita and Clip Studio Paint styles,
Pan for the others).

## Modifier keys

Modifier keys are the first shortcut category. Holding one uses an action until
release, chosen per tool category, so Alt samples color with drawing, blending,
fill and gradient tools, sets the source with the Clone Stamp and Healing Brush,
and does nothing with selection tools, which keep their own Alt behavior, or
with the Spot Healing Brush, which has no source to set. With a tool filter, the
shortcuts page shows each modifier key's action for that kind of tool. Space
pans, Ctrl+Space zooms, Alt+Space or Ctrl+Alt+Space zooms out, and Shift+Space
rotates ([canvas navigation](shared-ui.md#drawing-and-navigation)). With a tool that has a
brush size, dragging with Ctrl+Alt held resizes the brush from its current size:
right makes it larger, left smaller, and the outline stays where the drag began.
Four actions resize the brush, all scaled by the zoom. By radius, the default,
adds twice the horizontal drag to the diameter like Photoshop and Clip Studio
Paint; by diameter adds it once like Krita, whose style uses it, and scales only
above 100% zoom. The two (start from smallest) actions use the straight drag distance in any direction instead of
the current size: by radius keeps the circle's edge under the pointer, and by
diameter stretches the circle from the press to the pointer like PaintTool SAI
and GIMP, whose style uses it. Escape puts the size back. Holding Ctrl+Shift and
clicking picks the topmost
visible layer whose pixels cover that point by at least 5% (Ctrl while using Move
in Photoshop Style and Affinity Style; R in Krita Style, where Shift+Space still
rotates). With a brush-painting tool, holding Shift (V in Krita Style) previews
and draws a straight line from the end of the last stroke to the release point,
or from press to release when no earlier stroke exists in the drawing, using
even pressure and exact endpoints while keeping Shift free for Selection Brush
and tools with their own Shift behavior. Any key or button
can be a modifier key, alone or with Shift, Ctrl or Alt, including the right mouse
button, letters, F13–F24, gamepad and tablet pad buttons. By default the right mouse
button pans (and samples color in Clip Studio Paint Style); the middle button always
pans. Pressing a right-button modifier applies the action and starts the contact
together, and releasing ends it. A saved modifier table without a right-button entry
keeps panning. Escape stays free to cancel recording. A key is either a shortcut or a
modifier key, never both; recording one against the other offers Reassign, and
recording an existing modifier key opens it.
Hosts choose modifier actions through `OpenModifierPicker` and `ChooseAction`.

The table is derived from the keymap until the artist edits it, then stored
whole in `hold_keys`. While drawing, every fully held entry is in effect; a
combination such as Ctrl+Space replaces the keys it contains, and among equals
the newest press wins. Releasing returns to the earlier hold, or to the tool
captured before the first hold. A hold pressed or released during a stroke
applies when the stroke finishes. Blur ends every hold. Explicitly choosing a
tool ends tool holds until their keys are released. Modifiers owned by a hold do
not change later chords, so Ctrl+Z still undoes while Ctrl samples.

## Keymap presets, import and export

[`keymaps.rs`](../../crates/layer-ui/src/keymaps.rs) holds versioned keymap
presets as data. Each preset records:

- ID, revision and title
- The source application, version or checked date, and keyboard layout
- Source links
- Binding and gesture overlays
- Explicit differences from the source application

Bindings resolve in layers: CapyCanvas defaults, then the chosen preset, then
the user's overrides. Choosing or changing a preset never touches overrides.
Resetting one shortcut returns it to the preset's binding.

The presets are Photoshop Style, Krita Style, GIMP Style, Affinity Style, Clip
Studio Paint Style and Procreate Style. Each preset records its source links and
reproduces only bindings verified against them, mapped to actions with the same
meaning in CapyCanvas. Everything else is listed
as a difference, for example:

- Photoshop's F screen-mode cycle
- Procreate's QuickMenu

Unverified rows are never shipped as bindings. A preset change that alters
bindings needs a new revision. The shortcuts page marks a saved keymap with an
older revision as outdated.

Shared restoration and keymap import reject text larger than 1 MiB before JSON
parsing. Hosts also bound file acquisition before passing text to Rust.

Keymap files use the `.capykeys` extension, format `capycanvas-keymap`, version
1. A file contains the preset reference, shortcut overrides, gesture overrides,
per-tool pen buttons and a customized modifier key table. Export is
deterministic. Import is previewed before anything changes:

- The preview lists added, changed and removed bindings, and unavailable
  actions or presets.
- Imported bindings merge over the current overrides and take their chords from
  other actions.
- Unknown action IDs are reported and not applied.
- Files from a newer format version are refused.

Each shell provides the file chooser. Linux uses the desktop portal's file
chooser, Web uses a download link and a file input, Android uses the Storage Access Framework,
Windows uses the common item dialogs, and macOS and iPadOS use the system file exporter and importer
and read the chosen file on the file queue.

The binding editor shows the action's description, its keys and default, and
any chord that a more or less specific scope resolves differently.

## Remotes and gamepads

Keyboard-emulating remotes, foot pedals and page turners work through ordinary
key events and can be bound like any key. That includes F13–F24 and volume or
media keys, which hosts may report as, for example, `AudioVolumeUp` or
`AudioRaiseVolume`. Rust stores one canonical name for each such key, such as
`volumeup`. On Android and Windows an unbound volume or media key keeps its
system meaning. The app claims it only while a shortcut or modifier key uses it,
or while a shortcut is being recorded.

Standard-layout gamepad buttons record and resolve as keys named `gamepad_a`,
`gamepad_r1` and so on. macOS and iPadOS read the GameController framework's
extended gamepad and send its input to the key editor window. Gamepad buttons do
not repeat natively, so the Apple adapter repeats a held button after 500 ms and
then every 50 ms, and only repeatable bindings act on those repeats.

Sticks send their current deflection as `axes` input:

- The left stick pans.
- Pushing the right stick up zooms in.

Rust applies a 0.15 radial dead zone and a squared response, scaled by the
scroll pan and zoom speeds. It integrates motion on each frame, pauses it while a
stroke or other canvas contact owns the view, and clears it on blur. A
disconnect releases held buttons and centers the sticks on macOS and iPadOS.

A Bluetooth device works only when it presents one of these standard input
classes. Bluetooth support alone does not make a device compatible.

## Touch gestures and pen buttons

The Touch page maps finger taps and Pen & Mouse maps pen side buttons (or, on
iPad, Apple Pencil double-tap and squeeze) to the same shortcut definitions, and
the Quick Menus page manages each quick menu's tabs and openers (keys,
right-click, pen buttons, finger taps and Apple Pencil gestures). By default a
two-finger tap undoes, a three-finger tap redoes, and Pen button 1 samples color
while held, while the starter quick menu (**Essentials**) opens with Y,
right-click (except in Clip Studio Paint Style) and Pen button 2. Two more quick
menus hold one panel each: **Color** opens with Shift+C (except in GIMP Style)
and **Layers** with Shift+L. Four-finger taps and Pen button 3 on Linux,
Android and macOS do nothing until chosen. An unbound pen button
stays with the tablet driver and the host's previous behavior. Tap and Apple
Pencil overrides are stored under `gestures`, keyed by trigger ID. An empty
value turns off a default (or, for Apple Pencil, chooses Nothing instead of
following iPad Settings). Quick menus are stored in `quick_menus` and each
menu's last tab in `quick_menu_tabs`. A key or pen-button quick menu opener can
be set to **Show only while held** (stored in `while_held`) so releasing it
closes the menu without picking.

On iPad, when the shell reports iPad Settings › Apple Pencil, Pen & Mouse shows
an **Apple Pencil** group (in place of Pen buttons) with **Double-tap** and
**Squeeze (Apple Pencil Pro)**, and Quick Menus › **Add Shortcut** adds **Or
with Apple Pencil** cards and leaves out the pen side-button note and drawing.
With no override in `gestures` or `quick_menus`, both gestures follow iPad
Settings (Switch to Eraser, Switch to Last Tool, Show Tool Palette on the first
quick menu's last tab, Show Color Palette on the menu whose Color tab comes
earliest, Show Ink Attributes likewise for Tool Set; Off and a system
shortcut win over any choice saved in Capy and run nothing). Both gestures are
one-shot and open the shared finger-tap picker, which lists **iPad setting**
(for Apple Pencil), **Nothing**, **Quick Menus** and the actions. A gesture
opens a quick menu at the hovering tip, else the last Pencil position on the
canvas, else the center of the free canvas; repeating it closes the menu, while
another gesture's requested tab switches in place without overwriting the menu's
last tab unless the painter picks a tab. Removing a Pencil gesture from a menu's
Opens with sets it to Nothing rather than back to iPad setting.

Each pen button opens its own page with an action per tool category, stored
under `pen_buttons`. Tools, brushes and modes last while the button is held;
Sample Color also picks at the pen's canvas position on release (or on tap while
held, at most once per press), and other actions run once on press. The eraser end is a separate setting: it can
keep the current tool or switch to a drawing tool group while that end is near
the tablet, and it can paint with transparency. By default it erases with the
current brush.

Hosts supply native contact timestamps and optional platform touch slop,
long-press time and double-tap time (Android reads `ViewConfiguration`, Linux
portals may provide a drag threshold, and other hosts use the shared 8 pt slop,
400 ms hold and 300 ms double-tap defaults); the resolved policy carries over to
every drawing opened in the window. Touch and pen double-taps pair a first tap
that stayed within slop with a second press 40–300 ms after the first lift
(using the resolved maximum): on a control that drags, scrolls, yields to a
drag or sits in a scrolling list or sheet, the action commits on the second
lift, while a standalone control fires on the second press and drains that
contact through release; mouse keeps the operating system's double-click
timing. The shared recognizer turns a tap into an
action only when all of these hold:

- Two to four fingers land without lifting in between. A finger that lands while
  they lift starts the next tap, so quick repeated canvas taps may overlap.
- Every finger stays within the tap allowance of where it landed (the touch slop
  multiplied by the finger count: 16, 24, or 32 pt at the default 8 pt slop),
  including while the other fingers are still landing. A canvas pan, zoom, or
  rotation starts after one touch slop and does not rule out the tap.
- Every finger lifts within the 500 ms chord window.
- No pen, picker, placement or stroke owns the canvas.

A recognized tap restores the view its brief contacts moved. Hosts that
cannot supply timestamps send `time_ns: 0`, which disables taps.

Holding two or three fingers repeats the corresponding Undo or Redo binding
after the resolved long-press time (400 ms by default, measured from the latest
Down), once every 80 ms. Lifting any finger,
moving beyond touch slop, cancellation, or opening a popup stops repetition.
Releasing a repeated hold does not also invoke a tap. Other tap bindings do not
repeat. Indirect trackpad contacts support these holds and quick pinches while
leaving taps with the operating system.

A quick inward pinch fits the canvas at the nearest quarter turn to the angle
when you lift your fingers. It keeps any reflection. A quick outward pinch
returns to the view you had before pinching in.
[Quick pinch](../internals/gestures.md#quick-pinch) explains the flight between
the two views. Reduced motion makes both moves instant.
Other navigation leaves outward pinches as ordinary zoom. Both fingers must
move, finish the pinch within 300 ms and lift within 100 ms of each other.
Pans, cancellation and extra contacts cannot reset the view. Slow pinches
retain ordinary navigation.

Touch → Fingers includes separate **Quick pinch to fit** and
**Reverse pinch to restore view** switches. Both start on and are saved with the
application's input preferences. Turning either off leaves that pinch direction
as ordinary zoom. The same switches apply to touchscreen and trackpad contacts.

Three or four fingers scrub to clear the active layer with one Undo step. Either
count works because systems keep some for their own gestures: iPadOS keeps four
fingers and GNOME three. Windows and the Android tablets of TCL and Lenovo keep
both while their own gestures are on, and KDE Plasma always keeps both. Move all the
fingers together in any direction, reverse, then reverse again without lifting.
Each leg travels at least twice the host's touch slop (16 pt at the default
8 pt slop), and the gesture finishes within two seconds. So that a hand can swing
in its natural curve, each finger may drift sideways from its starting line by
three times touch slop (24 pt at 8 pt slop) or half the longest leg, whichever is
more. Three or four fingers never move the canvas, including during or after a failed
scrub. If a third finger lands within 200 ms of the second after a non-pinching
move starts, the view returns to where the first finger landed and the scrub
measures from there. Once complete, the scrub clears once per contact group.
The recognizer rejects sideways drift past the limit even on return, pinches,
circles, incomplete scrubs, a late or grazing third finger on a two-finger
transform, and extra or replaced fingers. Layer locks and Clear Layer's other
availability rules still apply; pen input, a picker, an open popup or an active
canvas edit cancels recognition. Every client except macOS
forwards touchscreen contacts; macOS forwards indirect trackpad contacts to the
same recognizer while retaining native two-finger navigation.

Side-button presses and releases arrive as `pen_button` input, never as pen
samples. They use the same hold lifecycle as held keys. A button pressed during
a stroke changes the tool only after the stroke ends, and blur releases it.
Linux reports the Wayland tablet tool's `BTN_STYLUS`, `BTN_STYLUS2` and
`BTN_STYLUS3` as Pen button 1, 2 and 3. Android reports `BUTTON_STYLUS_PRIMARY`,
`BUTTON_STYLUS_SECONDARY` and `BUTTON_TERTIARY`, and macOS reports right, middle
and other tablet buttons, as Pen button 1, 2 and 3. Windows reports the Windows
Ink barrel button as Pen button 1, in hover and in contact, and has no second
button, so Windows lists only Pen button 1. Web reports Pen button 1 and 2, and
iPadOS delivers no side buttons yet. Each client with a pen reports its eraser end as the Eraser
tool: Wayland's eraser tool type on Linux, `PEN_FLAG_ERASER` and
`PEN_FLAG_INVERTED` on Windows, Android's eraser tool type, pointer `buttons`
bit 32 on Web and `NSPointingDeviceType.eraser` in the ctk Apple client.
iPadOS does not show the pen button or eraser end rows until its host delivers
the same input.
iPadOS and Windows deliver finger taps with native touch timestamps and list the
tap rows; macOS trackpad contacts recognize scrubs, quick pinches and history
holds, and list no taps. Windows keeps three- and four-finger contacts for its
own touch gestures while those are on in Windows'
[Touch settings](https://support.microsoft.com/en-gb/windows/hardware/input-devices/touch-gestures-for-windows),
so only two-finger taps reach the app by default.

An Apple Pencil double-tap or squeeze follows the iPad's Apple Pencil setting.
iPadOS sends it as `stylus_action` input when that setting switches between the
current tool and the eraser, or the last used tool; the other choices do
nothing. The last used tool is the last one the artist chose, never one that a
held key or pen button selected. A switch during a stroke applies after the
stroke ends, and none applies while Settings, a popup or command search is open.

## Saving and loading

Saved app-state keys, IDs and enum names keep their stored names and meaning.
Never reuse or remove a released name; use Serde `rename` when only the Rust
name changes. Add defaults for new option fields, while keeping identity,
ownership and structural fields required. App-state objects ignore unknown
fields and retain their size and validation limits. Workspace and toolbar
readers also give an option field they can't read its default (the
`layer_ui::lenient` helpers), drop list elements and map entries they can't
read, and drop tiles, title-bar tools, panel controls and bubbles this build
doesn't offer before the usual validation. Preferences, editing state,
working state and workspace document versions do not require an exact match;
physical database schemas and file envelopes have their own admission rules.

A type or meaning change, including a fixed array's length, needs a concrete
conversion of the raw JSON before typed validation. Keep conversions from
1.0.15 onward so painters can skip releases; do not add speculative steps or
conversions for unreleased formats. Editing version 1 extends the two region
sources with Auto and converts numeric smoothing to Smooth edges. Preferences
fill a missing or unreadable `cursor_shape` and `brush_outline` from the
released `cursor` and `hide_cursor_while_drawing` keys, and saving still writes
those keys with the closest released look for older builds.
Merged saves can retain old versions and keys, so every conversion must be safe
to rerun on a partly upgraded document, filling or repairing only what the current
format lacks and preserving current fields already present.
Released fixtures and tolerance checks follow the
[testing guide](../development/testing.md#saved-data-compatibility).

Drawings and private recovery records follow the stricter
[package contract](../reference/capy-package.md#object-records-and-defaults).
Unknown session UI metadata fields are ignored, but invalid recovery structure
is preserved for explicit recovery or discard.

The host performs storage through its own APIs. Native clients write application
settings in the platform's config folder; the web client uses browser storage
([where the app keeps its files](../internals/storage.md)). A failed write must
be reported without blocking pen input.

Stored data may come from any build, older or newer. Editing state written by
1.0.15 is converted in memory before validation; loading does not rewrite it.
Preferences, editing and working state restore each readable top-level field
and use defaults for fields they cannot read. Inside a field, a list or map of
independent entries (palettes and their colors, color history, tool memory and
overrides, tool-slot choices, region values, shortcuts, gestures, pen buttons,
hold keys, tilt calibrations, slider bookmarks, saved canvas setups and named
export presets) drops only the entries it cannot read:

- Preferences: hosts pass the saved text to `UiAction::RestoreSavedSettings`, or
  to `Settings::restore` when they need settings before a session exists. Each
  field this build reads and validates is kept, and every other field keeps its
  default. Loading does not rewrite the saved copy; the next change replaces it.
- Editing: the existing storage worker restores fields with the window's
  language before workspace adoption, without a notice. Saves merge
  changed JSON paths, so painting history does not replace another window's
  palettes and different brushes keep independent overrides. Unchanged unreadable
  fields stay stored. On focus or resume, the worker reloads editing state and
  the window adopts unchanged paths after input ends, preserving its pending
  edits; see [editing saves](../internals/workspace-ownership.md).
- Export presets load through `ExportPresets::restore`. An unreadable metadata
  field uses its default while independent fields and valid profile references
  survive. The binary envelope, digest and size limits remain strict. The
  hidden-profile list keeps the IDs this build reads. The web color-preference database
  adds missing stores when its version changes and never deletes stored data.
- Workspaces: an item whose content can't be read still opens. An included
  workspace gets its starting layout, a custom workspace its saved starting
  layout or else the device's first included layout, and a saved toolbar keeps
  its name with the default tools. Opening writes nothing; the next save
  replaces the stored content. An item whose name or kind can't be read is left
  out of the list and kept. When no workspace can be listed, startup creates
  a new workspace from the included layout, without a notice.
  Only damaged storage (SQLite corruption, a Web store that can't be decoded,
  or an older store schema) is set aside, and its newest readable version copy
  takes its place with a notice and no question; see
  [workspace startup](../internals/workspace-ownership.md#startup-always-adopts-a-workspace).
- Caches discard data they cannot use.
- Artwork is never replaced automatically. A recovery copy this build cannot
  open is still offered, with Discard.

Only shortcut overrides are stored, so an unmodified default can evolve with the
app. New settings define their default and validation in Rust before a host adds
a control.

[`WorkspaceState`](../../crates/layer-ui/src/workspace.rs) has its own version
and validation for layout. Every host stores named workspaces through
`layer-workspace`, which saves them automatically; see the
[workspace manager](default-workspaces.md#workspace-manager). Preferences and
workspace state do not belong in a `.capy` project and do not count as unsaved
artwork.
