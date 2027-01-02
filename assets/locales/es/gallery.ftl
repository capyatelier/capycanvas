gallery-title = Dibujos
gallery-description = Explora y abre dibujos
gallery-empty-new = Nuevo dibujo
gallery-empty-import = Importar
gallery-select = Seleccionar
gallery-select-all = Seleccionar todo
gallery-select-done = Listo
gallery-selected-count = { $count ->
    [one] { $count } seleccionado
   *[other] { $count } seleccionados
}
gallery-import = Importar
gallery-import-from-photos = Fotos
gallery-import-from-files = Archivos
gallery-new-drawing = Nuevo
gallery-stack-default-name = Nueva carpeta
gallery-stack-count = { $count ->
    [one] { $count } dibujo
   *[other] { $count } dibujos
}
gallery-stack-item-count = { $count ->
    [one] { $count } elemento
   *[other] { $count } elementos
}
gallery-files-all = Todas las imágenes
gallery-files-drawings = Dibujos de Capy
gallery-no-drawings = No hay dibujos
gallery-unsaved = Sin guardar
gallery-unsaved-count = Sin guardar ({ $count })
gallery-no-unsaved = No hay dibujos sin guardar
gallery-save-all = Guardar todo
gallery-save-progress = Guardando { $current } de { $total }
gallery-recently-deleted = Eliminados recientemente
gallery-recently-deleted-note = Los dibujos aquí se borran después de 30 días.
gallery-recently-deleted-unavailable = Los dibujos descartados no se pueden mostrar en este momento.
gallery-badge-open = Abierto
gallery-badge-unsaved = Sin guardar
gallery-badge-on-device = Almacenamiento de la app
gallery-badge-cloud = Sin descargar
gallery-badge-downloading = Descargando…
gallery-action-open = Abrir
gallery-action-rename = Renombrar
gallery-action-duplicate = Duplicar
gallery-action-new-drawing = Nuevo dibujo…
gallery-action-import = Importar…
gallery-action-stack = Mover a carpeta…
gallery-action-ungroup = Desagrupar
gallery-action-unstack = Sacar de la carpeta
gallery-action-share = Compartir…
gallery-action-export = Exportar…
gallery-bulk-stack = Mover a carpeta
gallery-bulk-share = Compartir
gallery-bulk-export = Exportar
gallery-action-save-copy = Guardar una copia…
gallery-action-show-in-files = Mostrar en Archivos
gallery-action-show-in-finder = Mostrar en Finder
gallery-action-show-in-explorer = Mostrar en el Explorador
gallery-action-move-to-folder = Mover a { $folder }
gallery-action-delete = Eliminar
gallery-action-restore = Restaurar
gallery-action-delete-permanently = Eliminar permanentemente
gallery-action-empty-deleted = Vaciar eliminados recientemente…
gallery-action-retry = Reintentar
gallery-action-choose-folder = Elegir carpeta…
gallery-action-reconnect-folder = Reconectar carpeta…
gallery-folder-documents = Documentos
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = Almacenamiento de la app
gallery-folder-this-device = En este dispositivo
gallery-folder-browser = Almacenamiento del navegador
gallery-folder-on-my-ipad = En mi iPad
gallery-folder-on-my-iphone = En mi iPhone
gallery-notice-conflict = Se conservaron ambas copias de «{ $name }». Tu copia se guardó como «{ $copy }».
gallery-notice-folder-kept = «{ $name }» no se eliminó porque contiene otros archivos.
gallery-notice-icloud-off = iCloud Drive está desactivado. Los nuevos dibujos se guardan en este dispositivo.
gallery-notice-icloud-on = iCloud Drive está activado. Los nuevos dibujos se guardan en iCloud Drive.
gallery-notice-safari-storage = Safari puede eliminar los dibujos guardados en el navegador si no abres Capy Canvas durante 7 días. Añádelo a la pantalla de inicio o exporta copias.
gallery-banner-unreachable = No se puede acceder a { $folder }. Por ahora, los nuevos dibujos se guardan en { $place }.
gallery-banner-unreachable-no-fallback = No se puede acceder a tus dibujos. Guarda una copia en otro lugar para conservar los cambios.
gallery-banner-read-only = Tu carpeta de dibujos es de solo lectura. Guarda una copia en otro lugar para conservar los cambios.
gallery-banner-disk-full = No hay espacio suficiente para guardar «{ $name }». Libera espacio o guarda una copia en otro lugar.
gallery-error-name-empty = Escribe un nombre.
gallery-error-name-characters = Los nombres no pueden incluir /, \, :, *, ?, ", <, > ni |.
gallery-error-name-leading-dot = Los nombres no pueden empezar con un punto.
gallery-error-name-trailing = Los nombres no pueden terminar con un espacio ni con un punto.
gallery-error-name-reserved = Ese nombre no puede usarse para un archivo.
gallery-error-name-too-long = Ese nombre es demasiado largo.
gallery-error-name-exists = Ya existe un dibujo llamado «{ $name }» aquí.
gallery-error-stack-exists = Ya existe una carpeta llamada «{ $name }».
gallery-error-chooser = No se pudo abrir el selector de archivos.
gallery-error-add-folder = No se pudo añadir esta carpeta.
gallery-error-import = No se pudo abrir este archivo.
gallery-confirm-empty-deleted = { $count ->
    [one] ¿Eliminar permanentemente { $count } dibujo? Esta acción no se puede deshacer.
   *[other] ¿Eliminar permanentemente { $count } dibujos? Esta acción no se puede deshacer.
}
gallery-confirm-delete-permanently = ¿Eliminar permanentemente «{ $name }»? Esta acción no se puede deshacer.
gallery-confirm-discard = ¿Descartar los cambios de «{ $name }»?
gallery-confirm-discard-count = ¿Descartar los cambios de { $count } dibujos?
gallery-confirm-discard-new = Los dibujos que nunca se han guardado se cerrarán.
gallery-a11y-drawing = { $name }, { $width } por { $height }
gallery-a11y-drawing-open = { $name }, { $width } por { $height }, abierto
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } dibujo
   *[other] { $name }, { $count } dibujos
}
gallery-sidebar-add-folder = Añadir carpeta
gallery-sidebar-remove = Quitar de la barra lateral
gallery-sidebar-reconnect = Reconectar
gallery-sidebar-not-connected = Sin conexión
gallery-sidebar-app-storage-on-device = Almacenamiento local de la app
gallery-sidebar-in-browser = En este navegador
gallery-sidebar-device-documents = Documentos de este dispositivo
gallery-action-new-folder = Nueva carpeta
gallery-action-new-folder-prompt = Nueva carpeta…
gallery-import-progress = Convirtiendo { $current } de { $total }
gallery-import-tile-pending = Convirtiendo…
gallery-import-file-title = ¿Importar «{ $name }»?
gallery-import-file-body = Se crea un dibujo nuevo de Capy Canvas a partir del archivo. El archivo original no cambia.
gallery-a11y-importable = { $name }, archivo para importar
gallery-import-summary-title = { $count ->
    [one] Se importó { $count } dibujo
   *[other] Se importaron { $count } dibujos
}
gallery-import-summary-subtitle = { $count ->
    [one] De { $count } archivo
   *[other] De { $count } archivos
}
gallery-import-summary-with-changes = Importados con cambios
gallery-import-summary-with-all-layers = Importados
gallery-import-summary-failed = No se pudieron importar
gallery-import-summary-unsupported = No son dibujos ni imágenes
gallery-import-summary-show-all = Mostrar los { $count }
gallery-import-reason-cancelled = Cancelado
gallery-import-reason-unsupported = No es un dibujo ni una imagen.
gallery-starter-suspension-bridge = Puente colgante
gallery-starter-architectonic = Arquitectónica
gallery-starter-still-life = Bodegón
