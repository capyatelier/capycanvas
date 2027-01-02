gallery-title = Dessins
gallery-description = Parcourir et ouvrir les dessins
gallery-empty-new = Nouveau dessin
gallery-empty-import = Importer
gallery-select = Sélectionner
gallery-select-all = Tout sélectionner
gallery-select-done = Terminé
gallery-selected-count = { $count ->
    [one] { $count } sélectionné
   *[other] { $count } sélectionnés
}
gallery-import = Importer
gallery-import-from-photos = Photos
gallery-import-from-files = Fichiers
gallery-new-drawing = Nouveau
gallery-stack-default-name = Nouveau dossier
gallery-stack-count = { $count ->
    [one] { $count } dessin
   *[other] { $count } dessins
}
gallery-stack-item-count = { $count ->
    [one] { $count } élément
   *[other] { $count } éléments
}
gallery-files-all = Toutes les images
gallery-files-drawings = Dessins Capy
gallery-no-drawings = Aucun dessin
gallery-unsaved = Non enregistrés
gallery-unsaved-count = Non enregistrés ({ $count })
gallery-no-unsaved = Aucun dessin non enregistré
gallery-save-all = Tout enregistrer
gallery-save-progress = Enregistrement { $current } sur { $total }
gallery-recently-deleted = Supprimés récemment
gallery-recently-deleted-note = Les dessins ici sont supprimés au bout de 30 jours.
gallery-recently-deleted-unavailable = Les dessins abandonnés ne peuvent pas être affichés pour le moment.
gallery-badge-open = Ouvert
gallery-badge-unsaved = Non enregistré
gallery-badge-on-device = Stockage de l’app
gallery-badge-cloud = Non téléchargé
gallery-badge-downloading = Téléchargement…
gallery-action-open = Ouvrir
gallery-action-rename = Renommer
gallery-action-duplicate = Dupliquer
gallery-action-new-drawing = Nouveau dessin…
gallery-action-import = Importer…
gallery-action-stack = Déplacer dans un dossier…
gallery-action-ungroup = Dissocier
gallery-action-unstack = Retirer du dossier
gallery-action-share = Partager…
gallery-action-export = Exporter…
gallery-bulk-stack = Déplacer dans un dossier
gallery-bulk-share = Partager
gallery-bulk-export = Exporter
gallery-action-save-copy = Enregistrer une copie…
gallery-action-show-in-files = Afficher dans Fichiers
gallery-action-show-in-finder = Afficher dans le Finder
gallery-action-show-in-explorer = Afficher dans l’Explorateur
gallery-action-move-to-folder = Déplacer vers { $folder }
gallery-action-delete = Supprimer
gallery-action-restore = Restaurer
gallery-action-delete-permanently = Supprimer définitivement
gallery-action-empty-deleted = Vider Supprimés récemment…
gallery-action-retry = Réessayer
gallery-action-choose-folder = Choisir un dossier…
gallery-action-reconnect-folder = Reconnecter le dossier…
gallery-folder-documents = Documents
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = Stockage de l’app
gallery-folder-this-device = Sur cet appareil
gallery-folder-browser = Stockage du navigateur
gallery-folder-on-my-ipad = Sur mon iPad
gallery-folder-on-my-iphone = Sur mon iPhone
gallery-notice-conflict = Les deux copies de « { $name } » ont été conservées. Votre copie a été enregistrée sous « { $copy } ».
gallery-notice-folder-kept = « { $name } » n’a pas été supprimé car il contient d’autres fichiers.
gallery-notice-icloud-off = iCloud Drive est désactivé. Les nouveaux dessins sont enregistrés sur cet appareil.
gallery-notice-icloud-on = iCloud Drive est activé. Les nouveaux dessins sont enregistrés dans iCloud Drive.
gallery-notice-safari-storage = Safari peut supprimer les dessins conservés dans le navigateur si vous n’ouvrez pas Capy Canvas pendant 7 jours. Ajoutez-le à l’écran d’accueil ou exportez des copies.
gallery-banner-unreachable = Impossible d’accéder à { $folder }. Pour l’instant, les nouveaux dessins sont enregistrés dans { $place }.
gallery-banner-unreachable-no-fallback = Impossible d’accéder à vos dessins. Enregistrez une copie ailleurs pour conserver vos modifications.
gallery-banner-read-only = Votre dossier de dessins est en lecture seule. Enregistrez une copie ailleurs pour conserver vos modifications.
gallery-banner-disk-full = Espace insuffisant pour enregistrer « { $name } ». Libérez de l’espace ou enregistrez une copie ailleurs.
gallery-error-name-empty = Saisissez un nom.
gallery-error-name-characters = Les noms ne peuvent pas contenir /, \, :, *, ?, ", <, > ni |.
gallery-error-name-leading-dot = Les noms ne peuvent pas commencer par un point.
gallery-error-name-trailing = Les noms ne peuvent pas se terminer par un espace ou un point.
gallery-error-name-reserved = Ce nom ne peut pas être utilisé pour un fichier.
gallery-error-name-too-long = Ce nom est trop long.
gallery-error-name-exists = Un dessin nommé « { $name } » existe déjà ici.
gallery-error-stack-exists = Un dossier nommé « { $name } » existe déjà.
gallery-error-chooser = Impossible d’ouvrir le sélecteur de fichiers.
gallery-error-add-folder = Impossible d’ajouter ce dossier.
gallery-error-import = Impossible d’ouvrir ce fichier.
gallery-confirm-empty-deleted = { $count ->
    [one] Supprimer définitivement { $count } dessin ? Cette action est irréversible.
   *[other] Supprimer définitivement { $count } dessins ? Cette action est irréversible.
}
gallery-confirm-delete-permanently = Supprimer définitivement « { $name } » ? Cette action est irréversible.
gallery-confirm-discard = Abandonner les modifications de « { $name } » ?
gallery-confirm-discard-count = Abandonner les modifications de { $count } dessins ?
gallery-confirm-discard-new = Les dessins qui n’ont jamais été enregistrés seront fermés.
gallery-a11y-drawing = { $name }, { $width } par { $height }
gallery-a11y-drawing-open = { $name }, { $width } par { $height }, ouvert
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } dessin
   *[other] { $name }, { $count } dessins
}
gallery-sidebar-add-folder = Ajouter un dossier
gallery-sidebar-remove = Retirer de la barre latérale
gallery-sidebar-reconnect = Reconnecter
gallery-sidebar-not-connected = Non connecté
gallery-sidebar-app-storage-on-device = Stockage local de l’app
gallery-sidebar-in-browser = Dans ce navigateur
gallery-sidebar-device-documents = Documents sur cet appareil
gallery-action-new-folder = Nouveau dossier
gallery-action-new-folder-prompt = Nouveau dossier…
gallery-import-progress = Conversion { $current } sur { $total }
gallery-import-tile-pending = Conversion…
gallery-import-file-title = Importer « { $name } » ?
gallery-import-file-body = Un nouveau dessin Capy Canvas est créé à partir du fichier. Le fichier d’origine reste tel quel.
gallery-a11y-importable = { $name }, fichier à importer
gallery-import-summary-title = { $count ->
    [one] { $count } dessin importé
   *[other] { $count } dessins importés
}
gallery-import-summary-subtitle = { $count ->
    [one] À partir de { $count } fichier
   *[other] À partir de { $count } fichiers
}
gallery-import-summary-with-changes = Importés avec modifications
gallery-import-summary-with-all-layers = Importés
gallery-import-summary-failed = Importation impossible
gallery-import-summary-unsupported = Ni dessins ni images
gallery-import-summary-show-all = Afficher les { $count }
gallery-import-reason-cancelled = Annulé
gallery-import-reason-unsupported = Ni un dessin ni une image.
gallery-starter-suspension-bridge = Pont suspendu
gallery-starter-architectonic = Architectonique
gallery-starter-still-life = Nature morte
