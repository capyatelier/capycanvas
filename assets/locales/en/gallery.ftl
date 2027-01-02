gallery-title = Drawings
gallery-description = Browse and open drawings
gallery-empty-new = New drawing
gallery-empty-import = Import
gallery-select = Select
gallery-select-all = Select All
gallery-select-done = Done
gallery-selected-count = { $count } selected
gallery-import = Import
gallery-import-from-photos = Photos
gallery-import-from-files = Files
gallery-new-drawing = New
gallery-stack-default-name = New folder
gallery-stack-count = { $count ->
    [one] { $count } drawing
   *[other] { $count } drawings
}
gallery-stack-item-count = { $count ->
    [one] { $count } item
   *[other] { $count } items
}
gallery-files-all = All images
gallery-files-drawings = Capy drawings
gallery-no-drawings = No drawings
gallery-unsaved = Unsaved
gallery-unsaved-count = Unsaved ({ $count })
gallery-no-unsaved = No unsaved drawings
gallery-save-all = Save All
gallery-save-progress = Saving { $current } of { $total }
gallery-recently-deleted = Recently deleted
gallery-recently-deleted-note = Drawings here are removed after 30 days.
gallery-recently-deleted-unavailable = Drawings you discarded can’t be shown right now.
gallery-badge-open = Open
gallery-badge-unsaved = Unsaved
gallery-badge-on-device = App storage
gallery-badge-cloud = Not downloaded
gallery-badge-downloading = Downloading…
gallery-action-open = Open
gallery-action-rename = Rename
gallery-action-duplicate = Duplicate
gallery-action-new-drawing = New drawing…
gallery-action-import = Import…
gallery-action-stack = Move to folder…
gallery-action-ungroup = Ungroup
gallery-action-unstack = Remove from folder
gallery-action-share = Share…
gallery-action-export = Export…
gallery-bulk-stack = Move to folder
gallery-bulk-share = Share
gallery-bulk-export = Export
gallery-action-save-copy = Save a Copy…
gallery-action-show-in-files = Show in Files
gallery-action-show-in-finder = Show in Finder
gallery-action-show-in-explorer = Show in Explorer
gallery-action-move-to-folder = Move to { $folder }
gallery-action-delete = Delete
gallery-action-restore = Restore
gallery-action-delete-permanently = Delete permanently
gallery-action-empty-deleted = Empty Recently deleted…
gallery-action-retry = Retry
gallery-action-choose-folder = Choose folder…
gallery-action-reconnect-folder = Reconnect folder…
gallery-folder-documents = Documents
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = App storage
gallery-folder-this-device = On this device
gallery-folder-browser = Browser storage
gallery-folder-on-my-ipad = On My iPad
gallery-folder-on-my-iphone = On My iPhone
gallery-notice-conflict = Kept both copies of “{ $name }”. Your copy was saved as “{ $copy }”.
gallery-notice-folder-kept = “{ $name }” wasn’t deleted because it has other files in it.
gallery-notice-icloud-off = iCloud Drive is off. New drawings are saved on this device.
gallery-notice-icloud-on = iCloud Drive is on. New drawings are saved in iCloud Drive.
gallery-notice-safari-storage = Safari may delete drawings kept in the browser if you don’t open Capy Canvas for 7 days. Add it to your Home Screen, or export copies.
gallery-banner-unreachable = Can’t reach { $folder }. New drawings are saved in { $place } for now.
gallery-banner-unreachable-no-fallback = Can’t reach your drawings. Save a copy elsewhere to keep changes.
gallery-banner-read-only = Your drawings folder is read-only. Save a copy elsewhere to keep changes.
gallery-banner-disk-full = Not enough storage space to save “{ $name }”. Free space or save a copy elsewhere.
gallery-error-name-empty = Enter a name.
gallery-error-name-characters = Names can’t include /, \, :, *, ?, ", <, > or |.
gallery-error-name-leading-dot = Names can’t start with a dot.
gallery-error-name-trailing = Names can’t end with a space or dot.
gallery-error-name-reserved = That name can’t be used for a file.
gallery-error-name-too-long = That name is too long.
gallery-error-name-exists = A drawing named “{ $name }” already exists here.
gallery-error-stack-exists = A folder named “{ $name }” already exists.
gallery-error-chooser = Couldn’t open the file chooser.
gallery-error-add-folder = Couldn’t add this folder.
gallery-error-import = Couldn’t open this file.
gallery-confirm-empty-deleted = { $count ->
    [one] Permanently delete { $count } drawing? This can’t be undone.
   *[other] Permanently delete { $count } drawings? This can’t be undone.
}
gallery-confirm-delete-permanently = Permanently delete “{ $name }”? This can’t be undone.
gallery-confirm-discard = Discard changes to “{ $name }”?
gallery-confirm-discard-count = Discard changes to { $count } drawings?
gallery-confirm-discard-new = Drawings that have never been saved will close.
gallery-a11y-drawing = { $name }, { $width } by { $height }
gallery-a11y-drawing-open = { $name }, { $width } by { $height }, open
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } drawing
   *[other] { $name }, { $count } drawings
}
gallery-sidebar-add-folder = Add folder
gallery-sidebar-remove = Remove from sidebar
gallery-sidebar-reconnect = Reconnect
gallery-sidebar-not-connected = Not connected
gallery-sidebar-app-storage-on-device = On-device app storage
gallery-sidebar-in-browser = In this browser
gallery-sidebar-device-documents = Documents on this device
gallery-action-new-folder = New folder
gallery-action-new-folder-prompt = New folder…
gallery-import-progress = Converting { $current } of { $total }
gallery-import-tile-pending = Converting…
gallery-import-file-title = Import “{ $name }”?
gallery-import-file-body = This converts the file to Capy Canvas format. The original file won’t change.
gallery-a11y-importable = { $name }, file to import
gallery-import-summary-title = { $count ->
    [one] Imported { $count } drawing
   *[other] Imported { $count } drawings
}
gallery-import-summary-subtitle = { $count ->
    [one] From { $count } file
   *[other] From { $count } files
}
gallery-import-summary-with-changes = Imported with changes
gallery-import-summary-with-all-layers = Imported
gallery-import-summary-failed = Couldn’t import
gallery-import-summary-unsupported = Not drawings or images
gallery-import-summary-show-all = Show All { $count }
gallery-import-reason-cancelled = Cancelled
gallery-import-reason-unsupported = Not a drawing or image.
gallery-starter-suspension-bridge = Suspension bridge
gallery-starter-architectonic = Architectonic
gallery-starter-still-life = Still life
