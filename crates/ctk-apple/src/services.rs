use ctk_runtime::services::{
    DataKinds, FileChoice, FileFilter, FileHandle, PersistedFolder, ServiceError, SystemSettings,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(crate) const TEXT_TYPE: &str = "public.utf8-plain-text";
pub(crate) const PNG_TYPE: &str = "public.png";
pub(crate) const FILE_URL_TYPE: &str = "public.file-url";

pub(crate) fn chooser_extensions(filters: &[FileFilter]) -> Vec<&'static str> {
    let mut extensions: Vec<&'static str> = Vec::new();
    for extension in filters.iter().flat_map(|filter| filter.extensions.iter().copied()) {
        if !extensions.iter().any(|known| known.eq_ignore_ascii_case(extension)) {
            extensions.push(extension);
        }
    }
    extensions
}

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

pub(crate) fn pasteboard_kinds<S: AsRef<str>>(types: &[S], app: Option<&str>) -> DataKinds {
    types.iter().fold(DataKinds::empty(), |kinds, offered| kinds | match offered.as_ref() {
        TEXT_TYPE => DataKinds::TEXT,
        PNG_TYPE => DataKinds::PNG,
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
pub(crate) fn save_placeholder(name: &str) -> std::io::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let folder = std::env::temp_dir()
        .join(format!("ctk-save-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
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
pub(crate) use apple::{accessed_url, folder_content_types};

#[cfg(target_vendor = "apple")]
mod apple {
    use ctk_runtime::services::{
        ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest,
        FileHandle, Pending, PersistedFolder, PlatformServices, ServiceCapabilities, ServiceError,
        SystemSettings, SystemSettingsSource, complete_on_worker,
    };
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::msg_send;
    use objc2_foundation::{NSArray, NSLocale, NSString, NSURL};
    use std::sync::{Arc, Mutex};

    pub(crate) fn preferred_languages() -> Vec<String> {
        NSLocale::preferredLanguages().iter().map(|tag| tag.to_string()).collect()
    }

    pub(crate) struct AppleServices {
        app: Mutex<Option<&'static str>>,
        settings: SystemSettingsSource,
    }

    impl AppleServices {
        pub(crate) fn new(languages: Vec<String>) -> Self {
            Self { app: Mutex::default(), settings: SystemSettingsSource::new(SystemSettings { languages, ..SystemSettings::default() }) }
        }

        fn app_type(&self) -> Option<&'static str> { *self.app.lock().unwrap() }

        pub(crate) fn follow_languages(self: &Arc<Self>) {
            let Some(center) = AnyClass::get(c"NSNotificationCenter") else { return };
            let services = Arc::downgrade(self);
            let changed = RcBlock::new(move |_notification: *mut AnyObject| {
                if let Some(services) = services.upgrade() {
                    let settings = &services.settings;
                    settings.publish(super::with_languages(&settings.current(), preferred_languages()));
                }
            });
            let center: Retained<AnyObject> = unsafe { msg_send![center, defaultCenter] };
            let _observer: Retained<AnyObject> = unsafe {
                msg_send![&*center, addObserverForName: &*NSString::from_str("NSCurrentLocaleDidChangeNotification"),
                    object: Option::<&AnyObject>::None, queue: Option::<&AnyObject>::None, usingBlock: &*changed]
            };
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

        fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
            match source {
                ClipboardSource::Clipboard => super::pasteboard_kinds(&crate::pasteboard::types(), self.app_type()),
                ClipboardSource::Primary => DataKinds::empty(),
            }
        }

        fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
            let app = self.app_type();
            match source {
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
                *self.app.lock().unwrap() = Some(app.media_type);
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
                    let dest = super::save_placeholder(file.name()).map_err(|e| ServiceError::Failed(e.to_string()))?;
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
        let placeholder = save_placeholder("Sketch.capy").unwrap();
        assert_eq!((placeholder.file_name().unwrap().to_str(), std::fs::metadata(&placeholder).unwrap().len()), (Some("Sketch.capy"), 0));
        std::fs::remove_dir_all(placeholder.parent().unwrap()).unwrap();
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
