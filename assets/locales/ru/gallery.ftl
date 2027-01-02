gallery-title = Рисунки
gallery-description = Просмотр и открытие рисунков
gallery-empty-new = Новый рисунок
gallery-empty-import = Импорт
gallery-select = Выбрать
gallery-select-all = Выбрать все
gallery-select-done = Готово
gallery-selected-count = Выбрано: { $count }
gallery-import = Импорт
gallery-import-from-photos = Фото
gallery-import-from-files = Файлы
gallery-new-drawing = Создать
gallery-stack-default-name = Новая папка
gallery-stack-count = { $count ->
    [one] { $count } рисунок
    [few] { $count } рисунка
   *[many] { $count } рисунков
}
gallery-stack-item-count = { $count ->
    [one] { $count } элемент
    [few] { $count } элемента
   *[many] { $count } элементов
}
gallery-files-all = Все изображения
gallery-files-drawings = Рисунки { common-app-name }
gallery-no-drawings = Нет рисунков
gallery-unsaved = Несохранённые
gallery-unsaved-count = Несохранённые ({ $count })
gallery-no-unsaved = Нет несохранённых рисунков
gallery-save-all = Сохранить все
gallery-save-progress = Сохранение { $current } из { $total }
gallery-recently-deleted = Недавно удалённые
gallery-recently-deleted-note = Рисунки отсюда удаляются через 30 дней.
gallery-recently-deleted-unavailable = Отброшенные рисунки сейчас нельзя показать.
gallery-badge-open = Открыт
gallery-badge-unsaved = Не сохранён
gallery-badge-on-device = Хранилище приложения
gallery-badge-cloud = Не загружен
gallery-badge-downloading = Загрузка…
gallery-action-open = Открыть
gallery-action-rename = Переименовать
gallery-action-duplicate = Дублировать
gallery-action-new-drawing = Новый рисунок…
gallery-action-import = Импорт…
gallery-action-stack = Переместить в папку…
gallery-action-ungroup = Разгруппировать
gallery-action-unstack = Убрать из папки
gallery-action-share = Поделиться…
gallery-action-export = Экспорт…
gallery-bulk-stack = Переместить в папку
gallery-bulk-share = Поделиться
gallery-bulk-export = Экспорт
gallery-action-save-copy = Сохранить копию…
gallery-action-show-in-files = Показать в «Файлах»
gallery-action-show-in-finder = Показать в Finder
gallery-action-show-in-explorer = Показать в Проводнике
gallery-action-move-to-folder = Переместить в { $folder }
gallery-action-delete = Удалить
gallery-action-restore = Восстановить
gallery-action-delete-permanently = Удалить навсегда
gallery-action-empty-deleted = Очистить «Недавно удалённые»…
gallery-action-retry = Повторить
gallery-action-choose-folder = Выбрать папку…
gallery-action-reconnect-folder = Подключить папку снова…
gallery-folder-documents = Документы
gallery-folder-icloud = iCloud Drive
gallery-folder-on-device = Хранилище приложения
gallery-folder-this-device = На этом устройстве
gallery-folder-browser = Хранилище браузера
gallery-folder-on-my-ipad = На iPad
gallery-folder-on-my-iphone = На iPhone
gallery-notice-conflict = Сохранены обе копии «{ $name }». Ваша копия сохранена как «{ $copy }».
gallery-notice-folder-kept = Папка «{ $name }» не удалена, так как в ней есть другие файлы.
gallery-notice-icloud-off = iCloud Drive выключен. Новые рисунки сохраняются на этом устройстве.
gallery-notice-icloud-on = iCloud Drive включён. Новые рисунки сохраняются в iCloud Drive.
gallery-notice-safari-storage = Safari может удалить рисунки, хранящиеся в браузере, если не открывать { common-app-name } 7 дней. Добавьте приложение на экран «Домой» или экспортируйте копии.
gallery-banner-unreachable = Не удаётся открыть { $folder }. Пока новые рисунки сохраняются в разделе «{ $place }».
gallery-banner-unreachable-no-fallback = Не удаётся открыть ваши рисунки. Сохраните копию в другое место, чтобы не потерять изменения.
gallery-banner-read-only = Папка с рисунками доступна только для чтения. Сохраните копию в другое место, чтобы не потерять изменения.
gallery-banner-disk-full = Недостаточно места для сохранения «{ $name }». Освободите место или сохраните копию в другое место.
gallery-error-name-empty = Введите название.
gallery-error-name-characters = Название не может содержать /, \, :, *, ?, ", <, > или |.
gallery-error-name-leading-dot = Название не может начинаться с точки.
gallery-error-name-trailing = Название не может заканчиваться пробелом или точкой.
gallery-error-name-reserved = Это имя нельзя использовать для файла.
gallery-error-name-too-long = Слишком длинное название.
gallery-error-name-exists = Рисунок с названием «{ $name }» уже есть здесь.
gallery-error-stack-exists = Папка с названием «{ $name }» уже есть.
gallery-error-chooser = Не удалось открыть окно выбора файлов.
gallery-error-add-folder = Не удалось добавить эту папку.
gallery-error-import = Не удалось открыть этот файл.
gallery-confirm-empty-deleted = { $count ->
    [one] Удалить навсегда { $count } рисунок? Это действие нельзя отменить.
    [few] Удалить навсегда { $count } рисунка? Это действие нельзя отменить.
   *[many] Удалить навсегда { $count } рисунков? Это действие нельзя отменить.
}
gallery-confirm-delete-permanently = Удалить «{ $name }» навсегда? Это действие нельзя отменить.
gallery-confirm-discard = Отбросить изменения в «{ $name }»?
gallery-confirm-discard-count = { $count ->
    [one] Отбросить изменения в { $count } рисунке?
    [few] Отбросить изменения в { $count } рисунках?
   *[many] Отбросить изменения в { $count } рисунках?
}
gallery-confirm-discard-new = Рисунки, которые ни разу не сохранялись, закроются.
gallery-a11y-drawing = { $name }, { $width } на { $height }
gallery-a11y-drawing-open = { $name }, { $width } на { $height }, открыт
gallery-a11y-stack = { $count ->
    [one] { $name }, { $count } рисунок
    [few] { $name }, { $count } рисунка
   *[many] { $name }, { $count } рисунков
}
gallery-sidebar-add-folder = Добавить папку
gallery-sidebar-remove = Убрать с боковой панели
gallery-sidebar-reconnect = Подключить снова
gallery-sidebar-not-connected = Нет подключения
gallery-sidebar-app-storage-on-device = Локальное хранилище приложения
gallery-sidebar-in-browser = В этом браузере
gallery-sidebar-device-documents = Документы на этом устройстве
gallery-action-new-folder = Новая папка
gallery-action-new-folder-prompt = Новая папка…
gallery-import-progress = Преобразование { $current } из { $total }
gallery-import-tile-pending = Преобразование…
gallery-import-file-title = Импортировать «{ $name }»?
gallery-import-file-body = Из файла будет создан новый рисунок { common-app-name }. Исходный файл останется без изменений.
gallery-a11y-importable = { $name }, файл для импорта
gallery-import-summary-title = { $count ->
    [one] Импортирован { $count } рисунок
    [few] Импортировано { $count } рисунка
   *[many] Импортировано { $count } рисунков
}
gallery-import-summary-subtitle = { $count ->
    [one] Из { $count } файла
   *[other] Из { $count } файлов
}
gallery-import-summary-with-changes = Импортированы с изменениями
gallery-import-summary-with-all-layers = Импортированы
gallery-import-summary-failed = Не удалось импортировать
gallery-import-summary-unsupported = Не рисунки и не изображения
gallery-import-summary-show-all = Показать все ({ $count })
gallery-import-reason-cancelled = Отменено
gallery-import-reason-unsupported = Не рисунок и не изображение.
gallery-starter-suspension-bridge = Подвесной мост
gallery-starter-architectonic = Архитектоника
gallery-starter-still-life = Натюрморт
