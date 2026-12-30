use ctk_runtime::services::{
    Completion, DataKinds, FileChoice, FileFilter, FileHandle, PersistedFolder, PhotoRepresentation,
    PhotoRepresentationPicker, PlatformFile, ReadSeek, ServiceError, SystemSettings,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(crate) const TEXT_TYPE: &str = "public.utf8-plain-text";
pub(crate) const PNG_TYPE: &str = "public.png";
pub(crate) const SVG_TYPE: &str = "public.svg-image";
pub(crate) const SVG_MIME_TYPE: &str = "image/svg+xml";
pub(crate) const FILE_URL_TYPE: &str = "public.file-url";
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const IMAGE_TYPE: &str = "public.image";

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn chosen_photo_type(
    representations: &[PhotoRepresentation],
    pick: PhotoRepresentationPicker,
) -> &str {
    pick(representations)
        .and_then(|index| representations.get(index))
        .map_or(IMAGE_TYPE, |representation| representation.identifier.as_str())
}

pub(crate) fn chooser_extensions(filters: &[FileFilter]) -> Vec<&'static str> {
    let mut extensions: Vec<&'static str> = Vec::new();
    for extension in filters.iter().flat_map(|filter| filter.extensions.iter().copied()) {
        if !extensions.iter().any(|known| known.eq_ignore_ascii_case(extension)) {
            extensions.push(extension);
        }
    }
    extensions
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn save_name(name: &str, filters: &[FileFilter]) -> String {
    let extensions = chooser_extensions(filters);
    let typed = Path::new(name).extension().and_then(|typed| typed.to_str())
        .is_some_and(|typed| extensions.iter().any(|known| known.eq_ignore_ascii_case(typed)));
    match extensions.first() {
        Some(extension) if !typed => format!("{name}.{extension}"),
        _ => name.to_owned(),
    }
}

pub(crate) fn picked<S: AsRef<str>>(urls: &[S]) -> FileChoice {
    let files: Vec<FileHandle> = urls.iter().filter_map(|url| crate::drop::file(url.as_ref())).collect();
    if files.is_empty() { FileChoice::Cancelled } else { FileChoice::Selected(files) }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn keep_photo(loaded: &Path, suggested: Option<&str>) -> std::io::Result<FileHandle> {
    let loaded_name = loaded.file_name().ok_or_else(|| std::io::Error::other("The photo has no file name"))?;
    let name = match (suggested.and_then(|name| Path::new(name.trim()).file_name()), loaded.extension()) {
        (Some(name), Some(extension)) if Path::new(name).extension().is_none_or(|typed| !typed.eq_ignore_ascii_case(extension)) => {
            let mut named = name.to_os_string();
            named.push(".");
            named.push(extension);
            named
        }
        (Some(name), _) => name.to_os_string(),
        (None, _) => loaded_name.to_os_string(),
    };
    let kept = crate::drop::copy_aside(loaded, &name)?;
    Ok(FileHandle::new(PickedPhoto(FileHandle::local(kept))))
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) struct PickedPhotos {
    kept: crate::drop::Kept,
    done: Option<Completion<FileChoice>>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl PickedPhotos {
    pub(crate) fn new(count: usize, done: Completion<FileChoice>) -> Self {
        Self { kept: crate::drop::Kept::new(count), done: Some(done) }
    }

    pub(crate) fn answer(&mut self, item: usize, file: Option<FileHandle>) {
        if let Some(files) = self.kept.answer(item, file) && let Some(done) = self.done.take() {
            done(if files.is_empty() { Err(ServiceError::Failed("The photos could not be loaded".into())) } else { Ok(FileChoice::Selected(files)) });
        }
    }
}

struct PickedPhoto(FileHandle);

impl PlatformFile for PickedPhoto {
    fn name(&self) -> &str { self.0.name() }
    fn uri(&self) -> &str { self.0.uri() }
    fn local_path(&self) -> Option<&Path> { self.0.local_path() }
    fn byte_len(&self) -> Option<u64> { self.0.byte_len() }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { self.0.read() }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { self.0.write() }
}

impl Drop for PickedPhoto {
    fn drop(&mut self) {
        if let Some(folder) = self.0.local_path().and_then(Path::parent) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn pasteboard_kinds<S: AsRef<str>>(types: &[S], app: Option<&str>) -> DataKinds {
    types.iter().fold(DataKinds::empty(), |kinds, offered| kinds | match offered.as_ref() {
        TEXT_TYPE => DataKinds::TEXT,
        PNG_TYPE => DataKinds::PNG,
        SVG_TYPE | SVG_MIME_TYPE => DataKinds::SVG,
        FILE_URL_TYPE => DataKinds::FILES,
        other if Some(other) == app => DataKinds::APP,
        _ => DataKinds::empty(),
    })
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn with_languages(settings: &SystemSettings, languages: Vec<String>) -> SystemSettings {
    SystemSettings { languages, ..settings.clone() }
}

#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub(crate) fn persist_apple_folder<F>(
    file: &FileHandle,
    create_bookmark: F,
) -> Result<PersistedFolder, ServiceError>
where
    F: FnOnce(&Path) -> Result<String, String>,
{
    let path = file
        .local_path()
        .ok_or_else(|| ServiceError::Failed("Folder path is unavailable".into()))?;
    let mut persisted = ctk_runtime::services::default_persisted_folder(file);
    persisted.token = create_bookmark(path).map_err(ServiceError::Failed)?;
    Ok(persisted)
}

#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub(crate) fn share_placeholder(name: &str) -> std::io::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let folder = std::env::temp_dir()
        .join(format!("ctk-share-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&folder)?;
    let placeholder = folder.join(Path::new(name).file_name().ok_or_else(|| std::io::Error::other("The file has no name"))?);
    std::fs::File::create(&placeholder)?;
    Ok(placeholder)
}

pub(crate) type OpenFileHandler = Box<dyn Fn(Vec<PathBuf>) + Send>;

#[derive(Default)]
pub(crate) struct OpenedFiles {
    handler: Option<OpenFileHandler>,
    waiting: Vec<PathBuf>,
}

impl OpenedFiles {
    pub(crate) fn opened(&mut self, files: Vec<FileHandle>) {
        let paths = files.iter().filter_map(|file| file.local_path().map(Path::to_path_buf));
        match &self.handler {
            Some(handler) => handler(paths.collect()),
            None => self.waiting.extend(paths),
        }
    }

    pub(crate) fn listen(&mut self, handler: OpenFileHandler) {
        let waiting = std::mem::take(&mut self.waiting);
        if !waiting.is_empty() {
            handler(waiting);
        }
        self.handler = Some(handler);
    }
}

pub(crate) static OPENED: Mutex<OpenedFiles> = Mutex::new(OpenedFiles { handler: None, waiting: Vec::new() });

pub fn on_opened_files(handler: impl Fn(Vec<PathBuf>) + Send + 'static) {
    OPENED.lock().unwrap().listen(Box::new(handler));
}

#[cfg(target_vendor = "apple")]
pub(crate) use apple::{AppleServices, content_types, file_url, preferred_languages};
#[cfg(target_os = "ios")]
pub(crate) use apple::{OfferedFile, accessed_url, current_app_type, folder_content_types, item_representations, system_changed};

#[cfg(target_vendor = "apple")]
mod apple {
    use ctk_runtime::services::{
        ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest,
        FileHandle, Pending, PersistedFolder, PlatformServices, ServiceCapabilities, ServiceError,
        SystemSettings, SystemSettingsSource, complete_on_worker,
    };
    #[cfg(target_os = "ios")]
    use ctk_runtime::services::{PhotoRepresentation, PhotoRepresentationPicker};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::msg_send;
    use objc2_foundation::{NSArray, NSLocale, NSString, NSURL};
    #[cfg(target_os = "ios")]
    use objc2_foundation::NSItemProvider;
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    use std::sync::{Arc, Mutex};

    static APP_CLIP_TYPE: Mutex<Option<&'static str>> = Mutex::new(None);

    pub(crate) fn current_app_type() -> Option<&'static str> {
        *APP_CLIP_TYPE.lock().unwrap()
    }

    pub(crate) fn preferred_languages() -> Vec<String> {
        NSLocale::preferredLanguages().iter().map(|tag| tag.to_string()).collect()
    }

    pub(crate) struct AppleServices {
        settings: SystemSettingsSource,
    }

    impl AppleServices {
        pub(crate) fn new(languages: Vec<String>) -> Self {
            Self { settings: SystemSettingsSource::new(SystemSettings { languages, ..SystemSettings::default() }) }
        }

        fn republish(&self) {
            let next = super::with_languages(&self.settings.current(), preferred_languages());
            self.settings.publish(dispatch2::run_on_main(move |_| appearance::read(next)));
        }

        pub(crate) fn follow_system(self: &Arc<Self>) {
            self.republish();
            *WATCHED.lock().unwrap() = Arc::downgrade(self);
            let changed = RcBlock::new(|_notification: *mut AnyObject| system_changed());
            for (center, name) in appearance::observed() {
                let _observer: Retained<AnyObject> = unsafe {
                    msg_send![&*center, addObserverForName: &*name, object: Option::<&AnyObject>::None, queue: Option::<&AnyObject>::None, usingBlock: &*changed]
                };
            }
        }
    }

    static WATCHED: Mutex<std::sync::Weak<AppleServices>> = Mutex::new(std::sync::Weak::new());

    pub(crate) fn system_changed() {
        let watched = WATCHED.lock().unwrap().upgrade();
        if let Some(services) = watched { services.republish(); }
    }

    fn center(class: &std::ffi::CStr) -> Option<Retained<AnyObject>> {
        AnyClass::get(class).map(|class| unsafe { msg_send![class, defaultCenter] })
    }

    #[cfg(target_os = "macos")]
    mod appearance {
        use super::*;
        use objc2::Message;

        unsafe extern "C" {
            static NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification: &'static NSString;
            static NSSystemColorsDidChangeNotification: &'static NSString;
        }

        pub(super) fn observed() -> Vec<(Retained<AnyObject>, Retained<NSString>)> {
            let workspace = AnyClass::get(c"NSWorkspace").map(|class| {
                let shared: Retained<AnyObject> = unsafe { msg_send![class, sharedWorkspace] };
                unsafe { msg_send![&*shared, notificationCenter] }
            });
            [
                (center(c"NSNotificationCenter"), NSString::from_str("NSCurrentLocaleDidChangeNotification")),
                (center(c"NSNotificationCenter"), unsafe { NSSystemColorsDidChangeNotification }.retain()),
                (center(c"NSDistributedNotificationCenter"), NSString::from_str("AppleInterfaceThemeChangedNotification")),
                (workspace, unsafe { NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification }.retain()),
            ].into_iter().filter_map(|(center, name)| center.map(|center| (center, name))).collect()
        }

        pub(super) fn read(mut settings: SystemSettings) -> SystemSettings {
            let (Some(defaults), Some(workspace), Some(color), Some(space)) =
                (AnyClass::get(c"NSUserDefaults"), AnyClass::get(c"NSWorkspace"), AnyClass::get(c"NSColor"), AnyClass::get(c"NSColorSpace")) else { return settings };
            unsafe {
                let defaults: Retained<AnyObject> = msg_send![defaults, standardUserDefaults];
                let style: Option<Retained<NSString>> = msg_send![&*defaults, stringForKey: &*NSString::from_str("AppleInterfaceStyle")];
                settings.dark = Some(style.is_some_and(|style| style.to_string() == "Dark"));
                let chosen_accent: Option<Retained<AnyObject>> = msg_send![&*defaults, objectForKey: &*NSString::from_str("AppleAccentColor")];
                settings.accent = chosen_accent.and_then(|_| {
                    let accent: Retained<AnyObject> = msg_send![color, controlAccentColor];
                    let srgb: Retained<AnyObject> = msg_send![space, sRGBColorSpace];
                    let accent: Option<Retained<AnyObject>> = msg_send![&*accent, colorUsingColorSpace: &*srgb];
                    let channel = |value: f64| (value.clamp(0., 1.) * 255.).round() as u8;
                    accent.map(|accent| [
                        channel(msg_send![&*accent, redComponent]),
                        channel(msg_send![&*accent, greenComponent]),
                        channel(msg_send![&*accent, blueComponent]),
                    ])
                });
                let workspace: Retained<AnyObject> = msg_send![workspace, sharedWorkspace];
                settings.reduced_motion = msg_send![&*workspace, accessibilityDisplayShouldReduceMotion];
                settings.high_contrast = msg_send![&*workspace, accessibilityDisplayShouldIncreaseContrast];
            }
            settings
        }
    }

    #[cfg(target_os = "ios")]
    mod appearance {
        use super::*;
        use objc2::Message;

        unsafe extern "C" {
            static UIAccessibilityReduceMotionStatusDidChangeNotification: &'static NSString;
            static UIAccessibilityDarkerSystemColorsStatusDidChangeNotification: &'static NSString;
            fn UIAccessibilityIsReduceMotionEnabled() -> bool;
            fn UIAccessibilityDarkerSystemColorsEnabled() -> bool;
        }

        pub(super) fn observed() -> Vec<(Retained<AnyObject>, Retained<NSString>)> {
            let Some(center) = center(c"NSNotificationCenter") else { return Vec::new() };
            [
                NSString::from_str("NSCurrentLocaleDidChangeNotification"),
                unsafe { UIAccessibilityReduceMotionStatusDidChangeNotification }.retain(),
                unsafe { UIAccessibilityDarkerSystemColorsStatusDidChangeNotification }.retain(),
            ].into_iter().map(|name| (center.clone(), name)).collect()
        }

        pub(super) fn read(mut settings: SystemSettings) -> SystemSettings {
            let Some(screen) = AnyClass::get(c"UIScreen") else { return settings };
            unsafe {
                let screen: Retained<AnyObject> = msg_send![screen, mainScreen];
                let traits: Retained<AnyObject> = msg_send![&*screen, traitCollection];
                let style: isize = msg_send![&*traits, userInterfaceStyle];
                settings.dark = Some(style == 2);
                settings.reduced_motion = UIAccessibilityIsReduceMotionEnabled();
                settings.high_contrast = UIAccessibilityDarkerSystemColorsEnabled();
            }
            settings
        }
    }

    impl PlatformServices for AppleServices {
        fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
            dispatch2::DispatchQueue::main().exec_async(move || match crate::shell::native_window() {
                Some(native) => native.choose_files(request, done),
                None => done(Err(ServiceError::Failed("The window closed".into()))),
            });
            Pending::done()
        }

        #[cfg(target_os = "ios")]
        fn choose_photos(&self, pick: PhotoRepresentationPicker, done: Completion<FileChoice>) -> Pending {
            dispatch2::DispatchQueue::main().exec_async(move || match crate::shell::native_window() {
                Some(native) => native.choose_photos(pick, done),
                None => done(Err(ServiceError::Failed("The window closed".into()))),
            });
            Pending::done()
        }

        fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
            match source {
                #[cfg(target_os = "ios")]
                ClipboardSource::Clipboard => crate::pasteboard::kinds(current_app_type()),
                #[cfg(not(target_os = "ios"))]
                ClipboardSource::Clipboard => super::pasteboard_kinds(&crate::pasteboard::types(), current_app_type()),
                ClipboardSource::Primary => DataKinds::empty(),
            }
        }

        fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
            let app = current_app_type();
            match source {
                #[cfg(target_os = "ios")]
                ClipboardSource::Clipboard => crate::pasteboard::read_async(accept, app, done),
                #[cfg(not(target_os = "ios"))]
                ClipboardSource::Clipboard => complete_on_worker(done, move || Ok(crate::pasteboard::read(accept, app))),
                ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
            }
            Pending::done()
        }

        fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
            if source == ClipboardSource::Primary {
                complete_on_worker(done, || Err(ServiceError::Unsupported));
                return;
            }
            if let Some(app) = &payload.app {
                *APP_CLIP_TYPE.lock().unwrap() = Some(app.media_type);
            }
            complete_on_worker(done, move || crate::pasteboard::write(&payload));
        }

        fn open_uri(&self, uri: &str, done: Completion<()>) {
            let uri = uri.to_owned();
            dispatch2::DispatchQueue::main().exec_async(move || done(open_link(&uri)));
        }

        fn capabilities(&self) -> ServiceCapabilities {
            ServiceCapabilities {
                show_in_files: cfg!(target_os = "macos"),
                share_files: true,
                folder_picker: true,
                photo_picker: cfg!(target_os = "ios"),
                save_picker_empties_file: cfg!(target_os = "ios"),
                saves_download: false,
            }
        }

        fn reveal_file(&self, file: &FileHandle, done: Completion<()>) {
            #[cfg(target_os = "macos")]
            {
                let Some(path) = file.local_path().map(std::path::Path::to_path_buf) else {
                    complete_on_worker(done, || Err(ServiceError::Unsupported));
                    return;
                };
                dispatch2::DispatchQueue::main().exec_async(move || {
                    done(reveal_path_in_finder(&path));
                });
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = file;
                complete_on_worker(done, || Err(ServiceError::Unsupported));
            }
        }

        fn share_files(&self, files: Vec<FileHandle>, done: Completion<()>) {
            std::thread::spawn(move || {
                let prepared: Result<Vec<std::path::PathBuf>, ServiceError> = files.into_iter().map(|file| {
                    if let Some(path) = file.local_path() { return Ok(path.to_path_buf()); }
                    let dest = super::share_placeholder(file.name()).map_err(|e| ServiceError::Failed(e.to_string()))?;
                    let mut bytes = Vec::new();
                    std::io::Read::read_to_end(&mut file.read().map_err(|e| ServiceError::Failed(e.to_string()))?, &mut bytes)
                        .map_err(|e| ServiceError::Failed(e.to_string()))?;
                    std::fs::write(&dest, &bytes).map_err(|e| ServiceError::Failed(e.to_string()))?;
                    Ok(dest)
                }).collect();
                match prepared {
                    Ok(paths) => dispatch2::DispatchQueue::main().exec_async(move || match crate::shell::native_window() {
                        Some(native) => native.share_files(paths, done),
                        None => done(Err(ServiceError::Failed("The window closed".into()))),
                    }),
                    Err(e) => done(Err(e)),
                }
            });
        }
        fn persist_folder_access(&self, file: &FileHandle, done: Completion<PersistedFolder>) {
            let file = file.clone();
            complete_on_worker(done, move || {
                super::persist_apple_folder(&file, crate::gallery_fs::create_folder_bookmark)
            });
        }
        fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
    }

    fn open_link(uri: &str) -> Result<(), ServiceError> {
        let url = NSURL::URLWithString(&NSString::from_str(uri)).ok_or_else(|| ServiceError::Failed(format!("{uri} is not a link")))?;
        if open_url(&url) { Ok(()) } else { Err(ServiceError::Failed(format!("The system could not open {uri}"))) }
    }

    #[cfg(target_os = "macos")]
    fn open_url(url: &NSURL) -> bool {
        let Some(class) = AnyClass::get(c"NSWorkspace") else { return false };
        let workspace: Retained<AnyObject> = unsafe { msg_send![class, sharedWorkspace] };
        unsafe { msg_send![&*workspace, openURL: url] }
    }

    #[cfg(target_os = "macos")]
    fn reveal_path_in_finder(path: &std::path::Path) -> Result<(), ServiceError> {
        let Some(class) = AnyClass::get(c"NSWorkspace") else {
            return Err(ServiceError::Unsupported);
        };
        let workspace: Retained<AnyObject> = unsafe { msg_send![class, sharedWorkspace] };
        let urls = NSArray::from_retained_slice(&[file_url(path)]);
        let _: () = unsafe { msg_send![&*workspace, activateFileViewerSelectingURLs: &*urls] };
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn open_url(url: &NSURL) -> bool {
        let Some(class) = AnyClass::get(c"UIApplication") else { return false };
        let application: Retained<AnyObject> = unsafe { msg_send![class, sharedApplication] };
        let options = objc2_foundation::NSDictionary::<NSString, AnyObject>::new();
        let completion: Option<&block2::Block<dyn Fn(objc2::runtime::Bool)>> = None;
        let _: () = unsafe { msg_send![&*application, openURL: url, options: &*options, completionHandler: completion] };
        true
    }

    pub(crate) fn content_types(extensions: &[&str]) -> Retained<NSArray<AnyObject>> {
        let Some(class) = AnyClass::get(c"UTType") else { return NSArray::new() };
        let types: Vec<Retained<AnyObject>> = if extensions.is_empty() {
            let item: Option<Retained<AnyObject>> = unsafe { msg_send![class, typeWithIdentifier: &*NSString::from_str("public.item")] };
            item.into_iter().collect()
        } else {
            extensions.iter().filter_map(|extension| -> Option<Retained<AnyObject>> {
                unsafe { msg_send![class, typeWithFilenameExtension: &*NSString::from_str(extension)] }
            }).collect()
        };
        NSArray::from_retained_slice(&types)
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn folder_content_types() -> Retained<NSArray<AnyObject>> {
        let Some(class) = AnyClass::get(c"UTType") else { return NSArray::new() };
        let folder: Option<Retained<AnyObject>> = unsafe {
            msg_send![class, typeWithIdentifier: &*NSString::from_str("public.folder")]
        };
        let types: Vec<Retained<AnyObject>> = folder.into_iter().collect();
        NSArray::from_retained_slice(&types)
    }

    pub(crate) fn file_url(path: &std::path::Path) -> Retained<NSURL> {
        NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn item_representations(provider: &NSItemProvider) -> Vec<PhotoRepresentation> {
        let identifiers = provider.registeredTypeIdentifiers();
        let uttype_class = AnyClass::get(c"UTType");
        let raw_type: Option<Retained<AnyObject>> = uttype_class.and_then(|class| unsafe {
            msg_send![class, typeWithIdentifier: &*NSString::from_str("public.camera-raw-image")]
        });
        identifiers
            .iter()
            .map(|id| {
                let uttype: Option<Retained<AnyObject>> = uttype_class.and_then(|class| unsafe {
                    msg_send![class, typeWithIdentifier: &*id]
                });
                let extension = uttype.as_ref().and_then(|ty| {
                    let ext: Option<Retained<NSString>> =
                        unsafe { msg_send![&**ty, preferredFilenameExtension] };
                    ext.map(|ext| ext.to_string())
                });
                let is_camera_raw = match (&uttype, &raw_type) {
                    (Some(ty), Some(raw)) => unsafe { msg_send![&**ty, conformsToType: &**raw] },
                    _ => false,
                };
                PhotoRepresentation {
                    identifier: id.to_string(),
                    extension,
                    is_camera_raw,
                }
            })
            .collect()
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) struct OfferedFile {
        file: std::fs::File,
        path: std::path::PathBuf,
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    impl OfferedFile {
        pub(crate) fn open(path: &std::path::Path) -> std::io::Result<Self> {
            Ok(Self { file: std::fs::File::open(path)?, path: path.to_path_buf() })
        }

        pub(crate) fn placed(&self, choice: FileChoice) -> Result<FileChoice, ServiceError> {
            if choice != FileChoice::Cancelled || self.path.exists() {
                return Ok(choice);
            }
            let mut path = [0; libc::PATH_MAX as usize];
            if unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } == -1 {
                return Err(ServiceError::Failed(std::io::Error::last_os_error().to_string()));
            }
            let path = std::ffi::CStr::from_bytes_until_nul(&path).map_err(|error| ServiceError::Failed(error.to_string()))?;
            Ok(FileChoice::Selected(vec![FileHandle::local(std::ffi::OsStr::from_bytes(path.to_bytes()))]))
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn accessed_url(url: &NSURL) -> Option<String> {
        let _ = unsafe { url.startAccessingSecurityScopedResource() };
        url.absoluteString().map(|url| url.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn filter(extensions: &[&'static str]) -> FileFilter {
        FileFilter { name: "Images".into(), extensions: extensions.to_vec() }
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_cancel_after_the_dialog_moved_the_file_reports_where_it_went() {
        let folder = share_placeholder("Sketch.capy").unwrap().parent().unwrap().canonicalize().unwrap();
        let (staged, target) = (folder.join("Sketch.capy"), folder.join("Zeichnung \u{fc}.capy"));
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let offered = apple::OfferedFile::open(&staged).unwrap();
        assert_eq!(offered.placed(FileChoice::Cancelled), Ok(FileChoice::Cancelled));
        std::fs::rename(&staged, &target).unwrap();
        let Ok(FileChoice::Selected(files)) = offered.placed(FileChoice::Cancelled) else { panic!("the moved file was reported as cancelled") };
        assert_eq!(files.iter().map(|file| std::fs::read(file.local_path().unwrap()).unwrap()).collect::<Vec<_>>(), [b"new"]);
        assert_eq!(files[0].local_path().unwrap().parent(), Some(folder.as_path()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn mob_1_chooser_requests_and_pasteboard_types_convert_to_shared_kinds() {
        let filters = [filter(&["capy"]), filter(&["png", "PNG", "jpg"])];
        assert_eq!(chooser_extensions(&filters), ["capy", "png", "jpg"]);
        assert_eq!(save_name("Sketch", &filters), "Sketch.capy");
        assert_eq!(save_name("Sketch.PNG", &filters), "Sketch.PNG");
        assert_eq!(save_name("Notes.v2", &[]), "Notes.v2");
        assert_eq!(picked::<&str>(&[]), FileChoice::Cancelled);
        assert_eq!(picked(&["file:///Users/painter/Sky%20study.capy", "https://example.org/a.png"]),
            FileChoice::Selected(vec![FileHandle::local("/Users/painter/Sky study.capy")]));
        let offered = [TEXT_TYPE, PNG_TYPE, FILE_URL_TYPE, "application/x-capycanvas-clip", "public.tiff"];
        assert_eq!(pasteboard_kinds(&offered, None), DataKinds::TEXT | DataKinds::PNG | DataKinds::FILES);
        assert_eq!(pasteboard_kinds(&offered, Some("application/x-capycanvas-clip")),
            DataKinds::TEXT | DataKinds::PNG | DataKinds::FILES | DataKinds::APP);
        let placeholder = share_placeholder("Sketch.capy").unwrap();
        let parent = placeholder.parent().unwrap();
        assert!(parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("ctk-share-")));
        assert_eq!((placeholder.file_name().unwrap().to_str(), std::fs::metadata(&placeholder).unwrap().len()), (Some("Sketch.capy"), 0));
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn picked_photos_keep_their_name_and_type_until_the_import_lets_go_of_them() {
        let provided = std::env::temp_dir().join(format!("capy-photo-provider-{}", std::process::id()));
        std::fs::create_dir_all(&provided).unwrap();
        let loaded = provided.join("7F2A-version.HEIC");
        std::fs::write(&loaded, b"heic").unwrap();
        for (suggested, expected) in [
            (Some("IMG_0042"), "IMG_0042.HEIC"),
            (Some("Beach.heic"), "Beach.heic"),
            (Some("Trip/Harbor.jpeg"), "Harbor.jpeg.HEIC"),
            (Some("  "), "7F2A-version.HEIC"),
            (None, "7F2A-version.HEIC"),
        ] {
            let photo = keep_photo(&loaded, suggested).unwrap();
            let folder = photo.local_path().unwrap().parent().unwrap().to_path_buf();
            assert_eq!((photo.name(), std::fs::read(photo.local_path().unwrap()).unwrap()), (expected, b"heic".to_vec()), "{suggested:?}");
            let held = photo.clone();
            drop(photo);
            assert!(folder.is_dir(), "{suggested:?}: the copy stays while the import holds it");
            drop(held);
            assert!(!folder.exists(), "{suggested:?}: the copy goes once the import lets go");
        }
        std::fs::remove_dir_all(&provided).unwrap();
        assert!(keep_photo(&provided.join("gone.png"), Some("Gone")).is_err());
        let chosen = Arc::new(Mutex::new(Vec::new()));
        let pick = |count| {
            let sink = Arc::clone(&chosen);
            PickedPhotos::new(count, Box::new(move |choice| sink.lock().unwrap().push(choice)))
        };
        let [first, second] = [FileHandle::local("/tmp/IMG_0001.HEIC"), FileHandle::local("/tmp/IMG_0002.PNG")];
        let mut photos = pick(3);
        photos.answer(2, Some(second.clone()));
        photos.answer(1, None);
        assert!(chosen.lock().unwrap().is_empty(), "the import waits for every photo");
        photos.answer(0, Some(first.clone()));
        let mut failed = pick(2);
        failed.answer(1, None);
        failed.answer(0, None);
        let chosen = std::mem::take(&mut *chosen.lock().unwrap());
        assert_eq!(chosen[0], Ok(FileChoice::Selected(vec![first, second])), "photos keep the picked order and skip the ones that failed");
        assert!(matches!(chosen[1], Err(ServiceError::Failed(_))), "no photo loaded: {chosen:?}");
        assert_eq!(chosen.len(), 2);
    }

    #[test]
    fn i_20_a_locale_change_republishes_only_the_preferred_languages() {
        let source = ctk_runtime::services::SystemSettingsSource::new(SystemSettings { dark: Some(true), languages: vec!["en-US".into()], ..SystemSettings::default() });
        let published = Arc::new(Mutex::new(0));
        let count = Arc::clone(&published);
        source.subscribe(Arc::new(move || *count.lock().unwrap() += 1));
        for languages in [vec!["ja-JP".to_owned(), "en-US".to_owned()], vec!["ja-JP".to_owned(), "en-US".to_owned()]] {
            source.publish(with_languages(&source.current(), languages));
        }
        assert_eq!(*published.lock().unwrap(), 1, "an unchanged list notifies no one");
        assert_eq!((source.current().dark, source.current().languages.clone()), (Some(true), vec!["ja-JP".to_owned(), "en-US".to_owned()]));
    }

    #[test]
    fn mob_3_files_opened_before_the_app_listens_reach_it_first_and_in_order() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut opened = OpenedFiles::default();
        opened.opened(vec![FileHandle::local("/Users/painter/a.capy"), FileHandle::local("/Users/painter/b.png")]);
        let sink = Arc::clone(&received);
        opened.listen(Box::new(move |paths| sink.lock().unwrap().push(paths)));
        opened.opened(vec![FileHandle::local("/Users/painter/c.capy")]);
        assert_eq!(*received.lock().unwrap(), [
            vec![PathBuf::from("/Users/painter/a.capy"), PathBuf::from("/Users/painter/b.png")],
            vec![PathBuf::from("/Users/painter/c.capy")],
        ]);
    }

    #[test]
    fn persist_apple_folder_surfaces_bookmark_failure_instead_of_saving_raw_path() {
        let folder = FileHandle::local("/Users/painter/Projects/Comics");
        let err = persist_apple_folder(&folder, |_| Err("Could not save folder access".into()))
            .unwrap_err();
        assert_eq!(err, ServiceError::Failed("Could not save folder access".into()));

        let persisted = persist_apple_folder(&folder, |path| {
            assert_eq!(path, Path::new("/Users/painter/Projects/Comics"));
            Ok("bookmark:deadbeef".into())
        })
        .unwrap();
        assert_eq!(persisted.label, "Comics");
        assert_eq!(persisted.place.as_deref(), Some("Projects"));
        assert_eq!(persisted.token, "bookmark:deadbeef");

        struct VirtualFolder;
        impl ctk_runtime::services::PlatformFile for VirtualFolder {
            fn name(&self) -> &str { "Comics" }
            fn uri(&self) -> &str { "virtual://Comics" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ctk_runtime::services::ReadSeek>> {
                Err(std::io::Error::other("virtual"))
            }
            fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
                Err(std::io::Error::other("virtual"))
            }
        }
        let non_local = FileHandle::new(VirtualFolder);
        assert!(matches!(
            persist_apple_folder(&non_local, |_| unreachable!()),
            Err(ServiceError::Failed(_))
        ));
    }
}
