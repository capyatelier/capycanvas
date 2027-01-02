gallery-title = Disegni
gallery-description = Sfoglia e apri i disegni
gallery-empty-new = Nuovo disegno
gallery-empty-import = Importa
gallery-select = Seleziona
gallery-select-all = Seleziona tutto
gallery-select-done = Fine
gallery-selected-count = { $count ->
    [one] { $count } selezionato
   *[other] { $count } selezionati
}
gallery-import = Importa
gallery-import-from-photos = Foto
gallery-import-from-files = File
gallery-new-drawing = Nuovo
gallery-stack-default-name = Nuova cartella
gallery-stack-count = { $count ->
    [one] { $count } disegno
   *[other] { $count } disegni
}
gallery-stack-item-count = { $count ->
    [one] { $count } elemento
   *[other] { $count } elementi
}
gallery-files-all = Tutte le immagini
gallery-files-drawings = Disegni Capy
gallery-no-drawings = Nessun disegno
gallery-unsaved = Non salvati
gallery-unsaved-count = Non salvati ({ $count })
gallery-no-unsaved = Nessun disegno non salvato
gallery-save-all = Salva tutto
gallery-save-progress = Salvataggio di { $current } di { $total }
gallery-recently-deleted = Eliminati di recente
gallery-recently-deleted-note = I disegni qui vengono rimossi dopo 30 giorni.
gallery-recently-deleted-unavailable = Al momento non è possibile mostrare i disegni scartati.
gallery-badge-open = Aperto
gallery-badge-unsaved = Non salvato
gallery-badge-on-device = Spazio dell’app
gallery-badge-cloud = Non scaricato
gallery-badge-downloading = Download…
gallery-action-open = Apri
gallery-action-rename = Rinomina
gallery-action-duplicate = Duplica
gallery-action-new-drawing = Nuovo disegno…
gallery-action-import = Importa…
gallery-action-stack = Sposta nella cartella…
gallery-action-ungroup = Separa
gallery-action-unstack = Rimuovi dalla cartella
gallery-action-share = Condividi…
gallery-action-export = Esporta…
gallery-bulk-stack = Sposta nella cartella
gallery-bulk-share = Condividi
gallery-bulk-export = Esporta
gallery-action-save-copy = Salva una copia…
gallery-action-show-in-files = Mostra in File
gallery-action-show-in-finder = Mostra nel Finder
gallery-action-show-in-explorer = Mostra in Esplora file
gallery-action-move-to-folder = Sposta in { $folder }
gallery-action-delete = Elimina
gallery-action-restore = Ripristina
gallery-action-delete-permanently = Elimina definitivamente
gallery-action-empty-deleted = Svuota Eliminati di recente…
gallery-action-retry = Riprova
gallery-action-choose-folder = Scegli cartella…
gallery-action-reconnect-folder = Ricollega cartella…
gallery-folder-documents = Documenti
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = Spazio dell’app
gallery-folder-this-device = Su questo dispositivo
gallery-folder-browser = Spazio del browser
gallery-folder-on-my-ipad = Su iPad
gallery-folder-on-my-iphone = Su iPhone
gallery-notice-conflict = Entrambe le copie di «{ $name }» sono state conservate. La tua copia è stata salvata come «{ $copy }».
gallery-notice-folder-kept = «{ $name }» non è stata eliminata perché contiene altri file.
gallery-notice-icloud-off = iCloud Drive è disattivato. I nuovi disegni vengono salvati su questo dispositivo.
gallery-notice-icloud-on = iCloud Drive è attivo. I nuovi disegni vengono salvati su iCloud Drive.
gallery-notice-safari-storage = Safari può eliminare i disegni salvati nel browser se non apri Capy Canvas per 7 giorni. Aggiungilo alla schermata Home o esporta copie.
gallery-banner-unreachable = Impossibile accedere a { $folder }. Per ora i nuovi disegni vengono salvati in { $place }.
gallery-banner-unreachable-no-fallback = Impossibile accedere ai tuoi disegni. Salva una copia altrove per conservare le modifiche.
gallery-banner-read-only = La cartella dei disegni è di sola lettura. Salva una copia altrove per conservare le modifiche.
gallery-banner-disk-full = Spazio insufficiente per salvare «{ $name }». Libera spazio o salva una copia altrove.
gallery-error-name-empty = Inserisci un nome.
gallery-error-name-characters = I nomi non possono includere /, \, :, *, ?, ", <, > o |.
gallery-error-name-leading-dot = I nomi non possono iniziare con un punto.
gallery-error-name-trailing = I nomi non possono terminare con uno spazio o un punto.
gallery-error-name-reserved = Questo nome non può essere usato per un file.
gallery-error-name-too-long = Questo nome è troppo lungo.
gallery-error-name-exists = Qui esiste già un disegno chiamato «{ $name }».
gallery-error-stack-exists = Esiste già una cartella chiamata «{ $name }».
gallery-error-chooser = Impossibile aprire il selettore di file.
gallery-error-add-folder = Impossibile aggiungere questa cartella.
gallery-error-import = Impossibile aprire questo file.
gallery-confirm-empty-deleted = { $count ->
    [one] Eliminare definitivamente { $count } disegno? Questa azione non può essere annullata.
   *[other] Eliminare definitivamente { $count } disegni? Questa azione non può essere annullata.
}
gallery-confirm-delete-permanently = Eliminare definitivamente «{ $name }»? Questa azione non può essere annullata.
gallery-confirm-discard = Scartare le modifiche a «{ $name }»?
gallery-confirm-discard-count = Scartare le modifiche a { $count } disegni?
gallery-confirm-discard-new = I disegni mai salvati verranno chiusi.
gallery-a11y-drawing = { $name }, { $width } per { $height }
gallery-a11y-drawing-open = { $name }, { $width } per { $height }, aperto
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } disegno
   *[other] { $name }, { $count } disegni
}
gallery-sidebar-add-folder = Aggiungi cartella
gallery-sidebar-remove = Rimuovi dalla barra laterale
gallery-sidebar-reconnect = Riconnetti
gallery-sidebar-not-connected = Non connessa
gallery-sidebar-app-storage-on-device = Spazio locale dell’app
gallery-sidebar-in-browser = In questo browser
gallery-sidebar-device-documents = Documenti su questo dispositivo
gallery-action-new-folder = Nuova cartella
gallery-action-new-folder-prompt = Nuova cartella…
gallery-import-progress = Conversione di { $current } di { $total }
gallery-import-tile-pending = Conversione…
gallery-import-file-title = Importare «{ $name }»?
gallery-import-file-body = Dal file viene creato un nuovo disegno di Capy Canvas. Il file originale resta com’è.
gallery-a11y-importable = { $name }, file da importare
gallery-import-summary-title = { $count ->
    [one] Importato { $count } disegno
   *[other] Importati { $count } disegni
}
gallery-import-summary-subtitle = { $count ->
    [one] Da { $count } file
   *[other] Da { $count } file
}
gallery-import-summary-with-changes = Importati con modifiche
gallery-import-summary-with-all-layers = Importati
gallery-import-summary-failed = Impossibile importare
gallery-import-summary-unsupported = Non sono disegni o immagini
gallery-import-summary-show-all = Mostra tutti ({ $count })
gallery-import-reason-cancelled = Annullato
gallery-import-reason-unsupported = Non è un disegno o un’immagine.
gallery-starter-suspension-bridge = Ponte sospeso
gallery-starter-architectonic = Architettonica
gallery-starter-still-life = Natura morta
