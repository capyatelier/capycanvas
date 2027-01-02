# Where the app keeps its files

[Editor internals](README.md)

Every client sorts what it stores into five kinds, and each platform gives each
kind its own folder. Shared Rust names the stores inside those folders, in
[`StorageRoots`](../../crates/layer-host/src/storage.rs). Artwork the painter
saves goes wherever they choose, never into these folders.

## Kinds of files

| Kind | Stores | Lifetime |
| --- | --- | --- |
| Config | Preferences (`settings.json`), export presets | Kept; backed up. Reading never fails; unreadable fields keep their defaults. |
| Data | Workspaces, toolbars, palettes and tool memory (`workspaces/`), imported color profiles (`color-profiles/`), imported papers (`papers/`), added fonts (`fonts/`) | Kept; backed up. Never deleted automatically. |
| State | Restartable editing sessions, including drawings never saved to a file (`sessions/`); the last folder per file dialog (`file-dialogs/`); on Windows, a 256 KB record of the last steps for crash reports (`run-log/`) | Kept on this device; not backed up. |
| Cache | The latest copied image other apps paste from (`clipboard/`), compiled shader pipelines (`shaders/`) | Regenerated or replaced; the platform may clear it. |
| Temp | Copies of opened `.capy` files, parked drawing tabs, pasted images being read | Gone when the app stops. |

Temporary files are anonymous: a file is created in the temp folder and loses
its name as soon as it is open (unlinked on Unix, `DELETE_ON_CLOSE` on
Windows), so a crash leaves nothing behind. `layer_core::temp_files` creates
them; each host sets the folder once at startup, and opening a `.capy` file
fails if it has not. The few temporary files that need a name, such as a pasted
image a decoder reads, are removed when their reader finishes. Linux, Android and Windows also empty the
temp folder when the process that owns the installation starts; Apple clears the
app's `tmp` itself.

The workspace store holds the painter's palettes and custom workspaces. Its
worker restores editing fields with the window's language before returning
them; a field it can't read takes its default without a notice.
Saves merge only this window's changed JSON paths, keeping other windows' brush
overrides and palettes and unchanged unreadable fields; see
[editing saves](workspace-ownership.md).
A workspace or toolbar whose content can't be read opens with its fallback (see
[saving and loading](../ui/settings.md#saving-and-loading)); opening writes
nothing, and the next save replaces the stored content. Rows whose metadata
can't be read and unreadable pending deliveries stay in place, left out of the
list. When no workspace can be listed, startup creates a new workspace from the
included layout. SQLite corruption,
not-a-database errors and an older `user_version` rename the database and its
existing WAL/SHM sidecars to `workspaces.damaged.<uuid>.sqlite3` and matching
sidecar names. A Web store that isn't valid JSON, or doesn't decode at the
current schema or comes from an older one, moves to a `damaged:<uuid>` record.
In the same operation the newest retained version copy whose envelope reads
(SQLite `quick_check` at the current `user_version`; Web decode) moves into its
place and leaves the copy list, so each copy is installed at most once; without
one a fresh store starts. Startup then shows the restored-copy or damaged-store
notice, without buttons. Damaged copies are kept outside version-copy
retention. A failed set-aside continues in memory with the can't-open notice.
Newer schemas stay in place and show the newer-version notice. See
[workspace ownership](workspace-ownership.md#startup-always-adopts-a-workspace).
Keep released table layouts readable with concrete SQL conversions keyed by
`user_version`.

### Workspace version copies

The [design history](../history/saved-data-compatibility.md) records the rationale
and precedents for these copies and the other saved-data protections.

Before another version writes native workspace storage, its worker holds the
SQLite write transaction, copies the database to
`workspaces.<previous-version>.<uuid>.sqlite3`, and atomically records its version
in `last-version`, using the same JSON `VersionMarker` as Web. It holds the
version, legacy-copy identity and copies in publication order. An absent marker
or an unrecognized marker format uses `earlier` in the copy's name. The copy includes
committed WAL data. A failed copy leaves the marker unchanged and continues with
persistent storage; the next start tries the copy again. Changes to the size or
mtime of `workspaces.unreadable.sqlite3` or its nonempty WAL trigger another
legacy copy, regardless of whether the mtime increased.

After adopting a workspace, the worker keeps the ten newest published copies
within 256 MiB, retaining at least three even when they exceed the budget. Marker
order determines age; file timestamps do not. Unlisted native copies count as
oldest, and this start's copies are kept. A failed protection step defers pruning.

These copies protect the workspace store at capture time, including editing
state, toolbars and pending deliveries. Preferences, export presets, papers,
profiles and sessions have separate storage; they are not in this snapshot.
Copies do not coordinate different app versions or preserve later edits made by
another process. Returning to 1.0.15 or earlier can reset workspaces; those
builds retain only their single `unreadable` copy.

Web storage keeps `version` and `snapshot:workspaces.<version>.<uuid>` records
beside `database` and `unreadable` in IndexedDB's `workspace` object store.
The version record holds copy metadata and the last seen legacy-copy hash;
native markers identify the legacy database and WAL by size and mtime instead.
The first write publishes its copy, version and changes in one transaction;
transaction failure publishes none of them. On quota failure, the protecting
transaction runs once more without copy records or marker changes, so ordinary
saves can continue; a later start tries protection again. Other failures are
reported. Retention uses the copy metadata without reading every retained snapshot.

To restore a native copy, close every Capy Canvas process. Move the current
database and its `-wal` and `-shm` sidecars into a separate recovery folder.
Copy the chosen retained database to `workspaces.sqlite3`, leaving the retained
copy intact, and remove `last-version`. The next start protects the restored
database before writing it.

For Web, close the app's tabs and workers before using the browser's IndexedDB
tools for its origin. Export the current `database` record first. Replace its
`snapshot` string with the chosen retained record's `snapshot`, keeping its id
`database`. Set only `value.version` in the `version` record to an empty string;
keep its copy metadata, the retained copies and `unreadable` record. The next
start protects the restored data before writing it.

Native workspace connections enable SQLite defensive mode and disable trusted
schema before reading stored records. SQLite limits values and complete rows to
the 128 MiB workspace package size plus 64 KiB for row identity and framing, and
SQL text to 64 KiB.

External workspace packages remain untrusted. Packages are limited to 128 MiB,
and prepared writes are validated before they enter storage. Stored component
graphs retain their reference hash, depth and schema checks, and schema
inspection preserves newer versions before allowing a reset. Imported ICC and
effect source bytes remain untrusted when interpreted, even after storage in an
app-owned container. External photo decoding on Linux, Windows and Android uses the
confined decoder described in the [architecture](../architecture.md#files-and-other-host-services);
its temporary input, output and diagnostics are anonymous files in the existing
temp folder. Managed paper reloads continue to use their local PNG reader.

On adapters with pipeline-cache support, the native process GPU loads and saves
its [pipeline cache](shader-startup.md#what-a-restart-repeats) in `shaders/`, one checked file per backend, GPU and driver, kept across app updates and rewritten
after idle. Entries are reused for unchanged shaders and compilers; unreadable
or foreign data is discarded. Metal has no pipeline cache in wgpu, so Apple
relies on the system shader cache and writes no file there.

The paper library keeps each imported paper as `<id>.png`, a gray PNG named by
the SHA-256 of its samples, with its picker preview in `<id>.preview` and names
and order in `index.json`. PNGs and the index use the shared native atomic writer
([`papers.rs`](../../crates/layer-host/src/papers.rs)). A lost preview is
rebuilt from its PNG. Drawings embed the papers they use, so deleting a paper
changes no drawing. Paper images and the index use the shared native atomic
publisher, which flushes a private sibling before replacing the destination.

Drawings deleted from the app's own drawings folder move to
`recently-deleted/<folder id>/.recently-deleted` in data, outside the folder the
painter sees. Added folders keep theirs in their own `.recently-deleted`, hidden
on Windows. Older items in a home folder's `.recently-deleted` (`_.recently-deleted`
in Android's shared Documents) still list; the next delete, restore or delete
forever moves them to the private folder with their records, and that folder is
removed once it is empty. Listing moves nothing. Recently deleted also lists
discarded drawings, which stay in [session recovery](session-recovery.md).

## Folders on each platform

| Kind | Linux | Windows installer | Windows Store | Android | macOS and iPadOS | Web |
| --- | --- | --- | --- | --- | --- | --- |
| Config | `$XDG_CONFIG_HOME/capycanvas` | `%APPDATA%\CapyAtelier\CapyCanvas` | Package `LocalState` | `filesDir`; settings the Jetpack app saved are read from `SharedPreferences` | `Application Support/<bundle id>` | `localStorage` (preferences) and IndexedDB `capy-color-preferences` |
| Data | `$XDG_DATA_HOME/capycanvas` | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas` | Package `LocalState` | `filesDir` | `Application Support/<bundle id>` | IndexedDB `capycanvas.workspaces`, `capy-color-preferences` |
| State | `$XDG_STATE_HOME/capycanvas` | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas` | Package `LocalState` | `noBackupFilesDir` | `Application Support/<bundle id>/State`, excluded from backup | IndexedDB `capy-session-restart` |
| Cache | `$XDG_CACHE_HOME/capycanvas` | `%LOCALAPPDATA%\CapyAtelier\CapyCanvas\Cache` | Package `LocalCache` | `cacheDir` | `Caches/<bundle id>` | Service worker cache |
| Temp | `$XDG_CACHE_HOME/capycanvas/temp` | `%TEMP%\CapyCanvas` | Package `TempState` | `cacheDir/temp` | The app's `tmp` | Origin private file system |

Hosts find these folders through the platform's API (GLib, Known Folders or
`ApplicationData`, `Context`, `FileManager`), never by reading environment
variables themselves. Under Flatpak the same GLib calls resolve to
`~/.var/app/<app id>/`. Uninstalling a Windows Store, Android or Apple app
deletes its folders; the Windows installer and Linux packages leave them.

The web client asks the browser to keep its storage once when its recovery store
opens, and keeps the leave warning while a changed drawing's latest state is not
yet in its recovery copy; see [Web](../development/web.md).

## Development builds

Only packaged release builds use the release identity. Every other build has
its own, so it never opens an installed app's files or windows:

| Platform | Release | Development |
| --- | --- | --- |
| Linux | `art.capycanvas.CapyCanvas`, folders `capycanvas` | `art.capycanvas.CapyCanvas.Devel`, folders `capycanvas-devel` |
| Windows | `CapyCanvas` folders, or the Store package | `CapyCanvas-Dev` folders |
| Android | `art.capycanvas.editor` | `art.capycanvas.gpu` |
| macOS and iPadOS | `art.capycanvas.CapyCanvas` | `art.capycanvas.ctkbringup` |

The Linux, Windows and Apple host crates select the release identity with their
`release-identity` Cargo feature, which only the packaging scripts enable.

## Test storage

`CAPY_STORAGE_DIR` replaces every platform folder with subfolders of one private
folder: `config`, `data`, `state`, `cache` and `temp`. A relative name is a folder
inside the platform's temporary folder, so tests of sandboxed apps can name one
without knowing the app's container. Tests, fixtures and runners use it; nothing
else selects storage. Linux test builds store nothing
without it, and use its workspaces and sessions only when the test has created
`data/workspaces` or `state/sessions`.

## Adding a store

Decide which kind of file it is from the table above, name it in
`StorageRoots`, and add it to this page. User-created content belongs in data,
so that it is backed up and never discarded with a cache or a session.
