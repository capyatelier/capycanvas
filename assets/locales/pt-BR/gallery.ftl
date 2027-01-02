gallery-title = Desenhos
gallery-description = Navegue e abra desenhos
gallery-empty-new = Novo desenho
gallery-empty-import = Importar
gallery-select = Selecionar
gallery-select-all = Selecionar tudo
gallery-select-done = Concluído
gallery-selected-count = { $count ->
    [one] { $count } selecionado
   *[other] { $count } selecionados
}
gallery-import = Importar
gallery-import-from-photos = Fotos
gallery-import-from-files = Arquivos
gallery-new-drawing = Novo
gallery-stack-default-name = Nova pasta
gallery-stack-count = { $count ->
    [one] { $count } desenho
   *[other] { $count } desenhos
}
gallery-stack-item-count = { $count ->
    [one] { $count } item
   *[other] { $count } itens
}
gallery-files-all = Todas as imagens
gallery-files-drawings = Desenhos do Capy
gallery-no-drawings = Nenhum desenho
gallery-unsaved = Não salvos
gallery-unsaved-count = Não salvos ({ $count })
gallery-no-unsaved = Nenhum desenho não salvo
gallery-save-all = Salvar tudo
gallery-save-progress = Salvando { $current } de { $total }
gallery-recently-deleted = Excluídos recentemente
gallery-recently-deleted-note = Os desenhos daqui são removidos após 30 dias.
gallery-recently-deleted-unavailable = Os desenhos descartados não podem ser mostrados no momento.
gallery-badge-open = Aberto
gallery-badge-unsaved = Não salvo
gallery-badge-on-device = Armazenamento do app
gallery-badge-cloud = Não baixado
gallery-badge-downloading = Baixando…
gallery-action-open = Abrir
gallery-action-rename = Renomear
gallery-action-duplicate = Duplicar
gallery-action-new-drawing = Novo desenho…
gallery-action-import = Importar…
gallery-action-stack = Mover para pasta…
gallery-action-ungroup = Desagrupar
gallery-action-unstack = Remover da pasta
gallery-action-share = Compartilhar…
gallery-action-export = Exportar…
gallery-bulk-stack = Mover para pasta
gallery-bulk-share = Compartilhar
gallery-bulk-export = Exportar
gallery-action-save-copy = Salvar uma cópia…
gallery-action-show-in-files = Mostrar em Arquivos
gallery-action-show-in-finder = Mostrar no Finder
gallery-action-show-in-explorer = Mostrar no Explorador
gallery-action-move-to-folder = Mover para { $folder }
gallery-action-delete = Excluir
gallery-action-restore = Restaurar
gallery-action-delete-permanently = Excluir permanentemente
gallery-action-empty-deleted = Esvaziar excluídos recentemente…
gallery-action-retry = Tentar novamente
gallery-action-choose-folder = Escolher pasta…
gallery-action-reconnect-folder = Reconectar pasta…
gallery-folder-documents = Documentos
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = Armazenamento do app
gallery-folder-this-device = Neste dispositivo
gallery-folder-browser = Armazenamento do navegador
gallery-folder-on-my-ipad = No meu iPad
gallery-folder-on-my-iphone = No meu iPhone
gallery-notice-conflict = Mantivemos as duas cópias de “{ $name }”. Sua cópia foi salva como “{ $copy }”.
gallery-notice-folder-kept = “{ $name }” não foi excluída porque contém outros arquivos.
gallery-notice-icloud-off = O iCloud Drive está desativado. Os novos desenhos são salvos neste dispositivo.
gallery-notice-icloud-on = O iCloud Drive está ativado. Os novos desenhos são salvos no iCloud Drive.
gallery-notice-safari-storage = O Safari pode apagar os desenhos guardados no navegador se você não abrir o Capy Canvas por 7 dias. Adicione à Tela de Início ou exporte cópias.
gallery-banner-unreachable = Não é possível acessar { $folder }. Por enquanto, os novos desenhos são salvos em { $place }.
gallery-banner-unreachable-no-fallback = Não é possível acessar seus desenhos. Salve uma cópia em outro lugar para manter as alterações.
gallery-banner-read-only = Sua pasta de desenhos é somente leitura. Salve uma cópia em outro lugar para manter as alterações.
gallery-banner-disk-full = Espaço insuficiente para salvar “{ $name }”. Libere espaço ou salve uma cópia em outro lugar.
gallery-error-name-empty = Digite um nome.
gallery-error-name-characters = Os nomes não podem conter /, \, :, *, ?, ", <, > nem |.
gallery-error-name-leading-dot = Os nomes não podem começar com um ponto.
gallery-error-name-trailing = Os nomes não podem terminar com espaço ou ponto.
gallery-error-name-reserved = Esse nome não pode ser usado para um arquivo.
gallery-error-name-too-long = Esse nome é muito longo.
gallery-error-name-exists = Já existe um desenho chamado “{ $name }” aqui.
gallery-error-stack-exists = Já existe uma pasta chamada “{ $name }”.
gallery-error-chooser = Não foi possível abrir o seletor de arquivos.
gallery-error-add-folder = Não foi possível adicionar esta pasta.
gallery-error-import = Não foi possível abrir este arquivo.
gallery-confirm-empty-deleted = { $count ->
    [one] Excluir permanentemente { $count } desenho? Isso não pode ser desfeito.
   *[other] Excluir permanentemente { $count } desenhos? Isso não pode ser desfeito.
}
gallery-confirm-delete-permanently = Excluir permanentemente “{ $name }”? Isso não pode ser desfeito.
gallery-confirm-discard = Descartar alterações em “{ $name }”?
gallery-confirm-discard-count = Descartar alterações em { $count } desenhos?
gallery-confirm-discard-new = Os desenhos que nunca foram salvos serão fechados.
gallery-a11y-drawing = { $name }, { $width } por { $height }
gallery-a11y-drawing-open = { $name }, { $width } por { $height }, aberto
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } desenho
   *[other] { $name }, { $count } desenhos
}
gallery-sidebar-add-folder = Adicionar pasta
gallery-sidebar-remove = Remover da barra lateral
gallery-sidebar-reconnect = Reconectar
gallery-sidebar-not-connected = Desconectada
gallery-sidebar-app-storage-on-device = Armazenamento local do app
gallery-sidebar-in-browser = Neste navegador
gallery-sidebar-device-documents = Documentos neste dispositivo
gallery-action-new-folder = Nova pasta
gallery-action-new-folder-prompt = Nova pasta…
gallery-import-progress = Convertendo { $current } de { $total }
gallery-import-tile-pending = Convertendo…
gallery-import-file-title = Importar “{ $name }”?
gallery-import-file-body = Isso cria um novo desenho do Capy Canvas a partir do arquivo. O arquivo original continua como está.
gallery-a11y-importable = { $name }, arquivo para importar
gallery-import-summary-title = { $count ->
    [one] { $count } desenho importado
   *[other] { $count } desenhos importados
}
gallery-import-summary-subtitle = { $count ->
    [one] De { $count } arquivo
   *[other] De { $count } arquivos
}
gallery-import-summary-with-changes = Importados com alterações
gallery-import-summary-with-all-layers = Importados
gallery-import-summary-failed = Não foi possível importar
gallery-import-summary-unsupported = Não são desenhos nem imagens
gallery-import-summary-show-all = Mostrar todos os { $count }
gallery-import-reason-cancelled = Cancelado
gallery-import-reason-unsupported = Não é um desenho nem uma imagem.
gallery-starter-suspension-bridge = Ponte suspensa
gallery-starter-architectonic = Arquitetônica
gallery-starter-still-life = Natureza-morta
