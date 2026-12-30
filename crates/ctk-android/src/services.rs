use ctk_runtime::services::{AppData, Completion, DataKinds, FileChoice, FileChooserMode, FileChooserRequest, FileHandle, SystemSettings};

const UNKNOWN_TYPE: &str = "application/octet-stream";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ChooserIntent {
    pub(crate) save: bool,
    pub(crate) folder: bool,
    pub(crate) multiple: bool,
    pub(crate) name: String,
    pub(crate) mime_types: Vec<&'static str>,
    pub(crate) initial_uri: Option<String>,
}

pub(crate) fn chooser_intent(request: &FileChooserRequest) -> ChooserIntent {
    let extensions = request.filters.iter().flat_map(|filter| filter.extensions.iter().copied());
    let mut mime_types = Vec::new();
    for mime in extensions.flat_map(reported_types) {
        if !mime_types.contains(mime) { mime_types.push(*mime); }
    }
    let (save, folder, multiple, name) = match &request.mode {
        FileChooserMode::Open { multiple } => (false, false, *multiple, String::new()),
        FileChooserMode::OpenFolder => (false, true, false, String::new()),
        FileChooserMode::Save { name } => (true, false, false, name.clone()),
    };
    if save { mime_types.truncate(1); }
    if folder { mime_types.clear(); }
    if !folder && mime_types.is_empty() { mime_types.push(if save { UNKNOWN_TYPE } else { "*/*" }); }
    let initial_uri = request.folder.as_ref().map(|folder| folder.uri()).filter(|uri| uri.starts_with("content://")).map(str::to_owned);
    ChooserIntent { save, folder, multiple, name, mime_types, initial_uri }
}

pub(crate) fn deliver_choice(waiting: Option<Completion<FileChoice>>, choice: FileChoice, opens: bool, open: impl FnOnce(Vec<FileHandle>)) {
    match (waiting, choice) {
        (Some(done), choice) => done(Ok(choice)),
        (None, FileChoice::Selected(files)) if opens => open(files),
        (None, _) => {}
    }
}

pub(crate) fn chosen_file_name(uri: &str, name: String, taken_local_ms: Option<i64>) -> String {
    if !is_photo_picker_uri(uri) {
        return name;
    }
    let stem = taken_local_ms.filter(|ms| *ms > 0).map(taken_stamp).unwrap_or_default();
    match name.rsplit_once('.') {
        Some((_, extension)) if !extension.is_empty() => format!("{stem}.{extension}"),
        _ => stem,
    }
}

fn is_photo_picker_uri(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("content://") else { return false };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    authority.rsplit('@').next() == Some("media") && path.split('/').next().is_some_and(|segment| segment.starts_with("picker"))
}

fn taken_stamp(local_ms: i64) -> String {
    let seconds = local_ms.div_euclid(1000);
    let (days, time) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}.{:02}.{:02}", time / 3600, time / 60 % 60, time % 60)
}

fn reported_types(extension: &str) -> &'static [&'static str] {
    match extension.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "png" => &["image/png"],
        "jpg" | "jpeg" | "jpe" | "jfif" => &["image/jpeg"],
        "webp" => &["image/webp"],
        "gif" => &["image/gif"],
        "bmp" => &["image/bmp", "image/x-ms-bmp", "image/x-bmp"],
        "dib" => &["image/bmp", "image/x-ms-bmp", "image/x-bmp", UNKNOWN_TYPE],
        "tif" | "tiff" => &["image/tiff"],
        "heic" | "heif" | "hif" => &["image/heif", "image/heic"],
        "avif" => &["image/avif"],
        "tga" => &["image/x-tga", "image/tga", "image/x-targa", UNKNOWN_TYPE],
        "exr" => &["image/x-exr", UNKNOWN_TYPE],
        "jxl" => &["image/jxl"],
        "psd" => &["image/vnd.adobe.photoshop", "image/x-photoshop", "image/photoshop", "image/psd", "application/photoshop",
            "application/x-photoshop", "application/psd", UNKNOWN_TYPE],
        "psb" => &[UNKNOWN_TYPE, "image/vnd.adobe.photoshop", "image/x-photoshop", "image/photoshop", "image/psd",
            "application/photoshop", "application/x-photoshop", "application/psd"],
        "clip" => &["application/x-clip-studio-paint", UNKNOWN_TYPE],
        "procreate" => &["application/x-procreate", UNKNOWN_TYPE, "application/zip"],
        "ora" => &["image/openraster"],
        "icc" | "icm" => &["application/vnd.iccprofile", UNKNOWN_TYPE],
        "json" => &["application/json"],
        "txt" => &["text/plain"],
        _ => &[UNKNOWN_TYPE],
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ClipEntry {
    pub(crate) mime: String,
    pub(crate) text: Option<String>,
    pub(crate) uri: Option<String>,
    pub(crate) name: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ClipContents {
    pub(crate) app: Option<(String, Vec<u8>)>,
    pub(crate) entries: Vec<ClipEntry>,
}

pub(crate) const CLIP_FIELDS: usize = 4;

pub(crate) fn clip_contents(fields: &[Option<String>]) -> ClipContents {
    let [app_type, app_hex, items @ ..] = fields else { return ClipContents::default() };
    let app = app_type.clone().filter(|kind| !kind.is_empty()).zip(app_hex.as_deref().and_then(from_hex));
    let entries = items.as_chunks::<CLIP_FIELDS>().0.iter().map(|[mime, text, uri, name]| ClipEntry {
        mime: mime.clone().unwrap_or_default(),
        text: text.clone(),
        uri: uri.clone(),
        name: name.clone().unwrap_or_default(),
    }).collect();
    ClipContents { app, entries }
}

pub(crate) fn clip_kinds<S: AsRef<str>>(mime_types: &[S], app: bool) -> DataKinds {
    mime_types.iter().map(|mime| mime_kind(mime.as_ref())).fold(if app { DataKinds::APP } else { DataKinds::empty() }, |kinds, kind| kinds | kind)
}

fn mime_kind(mime: &str) -> DataKinds {
    match mime {
        "image/png" => DataKinds::PNG,
        "image/svg+xml" => DataKinds::SVG,
        mime if mime.starts_with("text/") && mime != "text/uri-list" => DataKinds::TEXT,
        _ => DataKinds::FILES,
    }
}

pub(crate) struct ClipPlan {
    pub(crate) text: Option<String>,
    pub(crate) png_uri: Option<String>,
    pub(crate) svg_uri: Option<String>,
    pub(crate) files: Vec<(String, String)>,
    pub(crate) app: Option<AppData>,
}

pub(crate) fn plan_clip_read(contents: ClipContents, accept: DataKinds, known_app: Option<&'static str>) -> ClipPlan {
    let mut plan = ClipPlan { text: None, png_uri: None, svg_uri: None, files: Vec::new(), app: None };
    plan.app = contents.app.and_then(|(kind, bytes)| known_app.filter(|known| *known == kind).map(|media_type| AppData { media_type, bytes: bytes.into() }))
        .filter(|_| accept.contains(DataKinds::APP));
    for entry in contents.entries {
        let kind = mime_kind(&entry.mime);
        match (entry.text, entry.uri) {
            (Some(text), None) if accept.contains(DataKinds::TEXT) => { plan.text.get_or_insert(text); }
            (_, Some(uri)) if kind == DataKinds::PNG && accept.contains(DataKinds::PNG) && plan.png_uri.is_none() => plan.png_uri = Some(uri),
            (_, Some(uri)) if kind == DataKinds::SVG && accept.contains(DataKinds::SVG) && plan.svg_uri.is_none() => plan.svg_uri = Some(uri),
            (_, Some(uri)) if accept.contains(DataKinds::FILES) && kind != DataKinds::TEXT => plan.files.push((uri, entry.name)),
            _ => {}
        }
    }
    plan
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    text.len().is_multiple_of(2).then_some(())?;
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TouchSettingsSnapshot {
    pub(crate) touch_slop_pt: Option<f32>,
    pub(crate) long_press_ms: Option<u32>,
    pub(crate) double_tap_ms: Option<u32>,
}

pub(crate) fn normalize_touch_settings(
    scaled_touch_slop_px: f32,
    density: f32,
    long_press_ms: i32,
    double_tap_ms: i32,
) -> TouchSettingsSnapshot {
    let touch_slop_pt = if scaled_touch_slop_px.is_finite()
        && scaled_touch_slop_px > 0.0
        && density.is_finite()
        && density > 0.0
    {
        Some(scaled_touch_slop_px / density)
    } else {
        None
    }
        .filter(|pt| pt.is_finite() && *pt > 0.0);
    let long_press_ms = u32::try_from(long_press_ms).ok().filter(|&ms| ms > 0);
    let double_tap_ms = u32::try_from(double_tap_ms)
        .ok()
        .filter(|&ms| ms >= ctk::MIN_DOUBLE_TAP_MS);
    TouchSettingsSnapshot { touch_slop_pt, long_press_ms, double_tap_ms }
}

pub(crate) const UI_MODE_NIGHT_MASK: i32 = 0x30;
pub(crate) const UI_MODE_NIGHT_NO: i32 = 0x10;
pub(crate) const UI_MODE_NIGHT_YES: i32 = 0x20;

pub(crate) fn dark_from_ui_mode(ui_mode: i32) -> Option<bool> {
    match ui_mode & UI_MODE_NIGHT_MASK {
        UI_MODE_NIGHT_YES => Some(true),
        UI_MODE_NIGHT_NO => Some(false),
        _ => None,
    }
}

pub(crate) fn with_languages(current: &SystemSettings, languages: Vec<String>) -> SystemSettings {
    SystemSettings { languages, ..current.clone() }
}

pub(crate) fn with_touch_settings(current: &SystemSettings, snapshot: TouchSettingsSnapshot) -> SystemSettings {
    SystemSettings {
        touch_slop_pt: snapshot.touch_slop_pt,
        long_press_ms: snapshot.long_press_ms,
        double_tap_ms: snapshot.double_tap_ms,
        ..current.clone()
    }
}

pub(crate) fn with_dark(current: &SystemSettings, dark: Option<bool>) -> SystemSettings {
    SystemSettings { dark, ..current.clone() }
}

pub(crate) fn initial_system_settings(
    languages: Vec<String>,
    touch: TouchSettingsSnapshot,
    dark: Option<bool>,
) -> SystemSettings {
    with_dark(&with_touch_settings(&SystemSettings { languages, ..SystemSettings::default() }, touch), dark)
}

#[cfg(target_os = "android")]
pub(crate) use platform::AndroidServices;

#[cfg(target_os = "android")]
mod platform {
    use crate::host::Host;
    use ctk_runtime::services::{
        ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest,
        FileHandle, Pending, PlatformServices, ServiceCapabilities, ServiceError,
        SystemSettingsSource, complete_on_worker,
    };
    use std::io::Read;
    use std::sync::Mutex;

    pub(crate) struct AndroidServices {
        host: &'static Host,
        app: Mutex<Option<&'static str>>,
        settings: SystemSettingsSource,
    }

    impl AndroidServices {
        pub(crate) fn new(host: &'static Host) -> Self {
            let initial = super::initial_system_settings(host.languages(), host.touch_settings(), host.dark());
            Self { host, app: Mutex::default(), settings: SystemSettingsSource::new(initial) }
        }

        pub(crate) fn locales_changed(&self) {
            self.settings.publish(super::with_languages(&self.settings.current(), self.host.languages()));
        }

        pub(crate) fn touch_settings_changed(&self) {
            self.settings.publish(super::with_touch_settings(&self.settings.current(), self.host.touch_settings()));
        }

        pub(crate) fn appearance_changed(&self) {
            self.settings.publish(super::with_dark(&self.settings.current(), self.host.dark()));
        }

        fn app_type(&self) -> Option<&'static str> { *self.app.lock().unwrap() }
    }

    fn read_payload(host: &'static Host, accept: DataKinds, known_app: Option<&'static str>) -> Result<Option<DataPayload>, ServiceError> {
        let plan = super::plan_clip_read(host.clipboard_contents(), accept, known_app);
        let png = match plan.png_uri {
            Some(uri) => {
                let mut bytes = Vec::new();
                host.open_content(&uri, "r").and_then(|mut file| file.read_to_end(&mut bytes)).map_err(|error| ServiceError::Failed(error.to_string()))?;
                Some(bytes.into())
            }
            None => None,
        };
        let svg = match plan.svg_uri {
            Some(uri) => {
                let mut bytes = Vec::new();
                host.open_content(&uri, "r").and_then(|mut file| file.read_to_end(&mut bytes)).map_err(|error| ServiceError::Failed(error.to_string()))?;
                Some(bytes.into())
            }
            None => None,
        };
        let files = plan.files.into_iter().map(|(uri, name)| crate::host::content_file(uri, name)).collect();
        Ok(DataPayload { text: plan.text, png, svg, files, app: plan.app }.accepted(accept))
    }

    impl PlatformServices for AndroidServices {
        fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
            self.host.choose_files(super::chooser_intent(&request), done);
            Pending::done()
        }

        fn choose_photos(
            &self,
            _pick: ctk_runtime::services::PhotoRepresentationPicker,
            done: Completion<FileChoice>,
        ) -> Pending {
            self.host.choose_photos(done);
            Pending::done()
        }

        fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
            match source {
                ClipboardSource::Clipboard => {
                    let (app, mime_types) = self.host.clipboard_types();
                    super::clip_kinds(&mime_types, app.is_some_and(|app| Some(app.as_str()) == self.app_type()))
                }
                ClipboardSource::Primary => DataKinds::empty(),
            }
        }

        fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
            let (host, known_app) = (self.host, self.app_type());
            match source {
                ClipboardSource::Clipboard => complete_on_worker(done, move || read_payload(host, accept, known_app)),
                ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
            }
            Pending::done()
        }

        fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
            if let Some(app) = &payload.app { *self.app.lock().unwrap() = Some(app.media_type); }
            let host = self.host;
            match source {
                ClipboardSource::Clipboard => complete_on_worker(done, move || host.write_clipboard(&payload).map_err(ServiceError::Failed)),
                ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
            }
        }

        fn open_uri(&self, uri: &str, done: Completion<()>) {
            let (host, uri) = (self.host, uri.to_owned());
            complete_on_worker(done, move || host.open_uri(&uri));
        }

        fn capabilities(&self) -> ServiceCapabilities {
            ServiceCapabilities {
                show_in_files: false,
                share_files: true,
                folder_picker: true,
                photo_picker: true,
                save_picker_empties_file: false,
                saves_download: false,
            }
        }

        fn saved_file(&self, uri: &str, name: &str) -> Option<FileHandle> {
            uri.starts_with("content://").then(|| crate::host::content_file(uri.to_owned(), name.to_owned()))
        }

        fn share_files(&self, files: Vec<FileHandle>, done: Completion<()>) {
            let host = self.host;
            complete_on_worker(done, move || {
                let mut prepared = Vec::with_capacity(files.len());
                for file in files {
                    let mut bytes = Vec::new();
                    file.read().and_then(|mut r| r.read_to_end(&mut bytes)).map_err(|e| ServiceError::Failed(e.to_string()))?;
                    prepared.push((file.name().to_owned(), bytes));
                }
                host.share_files(&prepared)
            });
        }

        fn release_folder_access(&self, token: &str) {
            if token.starts_with("content://") {
                self.host.release_folder_permission(token);
            }
        }

        fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::services::{FileFilter, FileHandle};
    use std::sync::Arc;

    fn request(mode: FileChooserMode, extensions: Vec<&'static str>, folder: Option<FileHandle>) -> FileChooserRequest {
        FileChooserRequest { mode, title: Arc::from("Open"), accept_label: Arc::from("Open"),
            filters: vec![FileFilter { name: Arc::from("Drawings"), extensions }], folder, staged: None }
    }

    #[test]
    fn photos_the_picker_names_by_media_id_take_their_date_taken_and_real_names_stay() {
        let picker = "content://media/picker/0/com.android.providers.media.photopicker/media/1000000033";
        let taken = Some(1_796_975_340_000);
        assert_eq!(chosen_file_name(picker, "1000000033.jpg".into(), taken), "2026-12-11 07.49.00.jpg");
        assert_eq!(chosen_file_name("content://media/picker_get_content/0/com.android.providers.media.photopicker/media/41", "41.png".into(),
            Some(951_782_400_000)), "2000-02-29 00.00.00.png");
        assert_eq!(chosen_file_name("content://10@media/picker/10/com.android.providers.media.photopicker/media/7", "7.webp".into(),
            Some(0)), ".webp", "a zero date taken is no date taken");
        assert_eq!(chosen_file_name(picker, "1000000033.jpg".into(), None), ".jpg", "no date taken leaves the default drawing name");
        assert_eq!(chosen_file_name(picker, "1000000033".into(), None), "");
        for (uri, name) in [
            ("content://com.android.externalstorage.documents/document/primary%3APictures%2FHarbor.jpg", "Harbor.jpg"),
            ("content://media/external/images/media/1000000033", "IMG_20261211_074900.jpg"),
            ("content://com.google.android.apps.photos.contentprovider/0/1/mediakey%3A%2Flocal/ORIGINAL/NONE/image%2Fjpeg/1", "PXL_2026.jpg"),
        ] {
            assert_eq!(chosen_file_name(uri, name.into(), taken), name, "{uri}");
        }
    }

    #[test]
    fn files_chosen_before_android_ended_the_app_are_opened_when_it_returns() {
        let chosen = || FileChoice::Selected(vec![FileHandle::local("/sdcard/Pictures/Harbor.jpg")]);
        let opened = |waiting, choice, opens| {
            let files = std::cell::RefCell::new(Vec::new());
            deliver_choice(waiting, choice, opens, |chosen| files.borrow_mut().extend(chosen));
            files.into_inner().iter().map(|file| file.name().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(opened(None, chosen(), true), ["Harbor.jpg"]);
        assert!(opened(None, chosen(), false).is_empty(), "a new export file or a folder is not a file to open");
        assert!(opened(None, FileChoice::Cancelled, true).is_empty());
        let (reply, replies) = std::sync::mpsc::channel();
        assert!(opened(Some(Box::new(move |choice| reply.send(choice).unwrap())), chosen(), true).is_empty());
        assert!(matches!(replies.try_recv().unwrap(), Ok(FileChoice::Selected(files)) if files.len() == 1));
    }

    #[test]
    fn mob_1_a_chooser_request_becomes_a_storage_access_intent() {
        let open = chooser_intent(&request(FileChooserMode::Open { multiple: true }, vec!["capy", "png", "JPG", "jpeg", "icc"], None));
        assert_eq!(open, ChooserIntent { save: false, folder: false, multiple: true, name: String::new(),
            mime_types: vec!["application/octet-stream", "image/png", "image/jpeg", "application/vnd.iccprofile"], initial_uri: None });
        let folder = FileHandle::new(TestFile("content://com.android.externalstorage.documents/tree/primary%3APictures"));
        let save = chooser_intent(&request(FileChooserMode::Save { name: "Sketch.png".into() }, vec!["png"], Some(folder.clone())));
        assert_eq!(save, ChooserIntent { save: true, folder: false, multiple: false, name: "Sketch.png".into(), mime_types: vec!["image/png"],
            initial_uri: Some("content://com.android.externalstorage.documents/tree/primary%3APictures".into()) });
        let tree = chooser_intent(&request(FileChooserMode::OpenFolder, vec![], Some(folder)));
        assert_eq!(tree, ChooserIntent { save: false, folder: true, multiple: false, name: String::new(),
            mime_types: Vec::new(), initial_uri: Some("content://com.android.externalstorage.documents/tree/primary%3APictures".into()) });
        let remembered = chooser_intent(&request(FileChooserMode::Open { multiple: false }, vec![], Some(FileHandle::local("/sdcard/Pictures"))));
        assert_eq!((remembered.mime_types, remembered.initial_uri), (vec!["*/*"], None), "a file path is not a storage access location");
        assert_eq!(chooser_intent(&request(FileChooserMode::Save { name: "a.capystrokes".into() }, vec!["capystrokes"], None)).mime_types,
            ["application/octet-stream"]);
    }

    #[test]
    fn opening_offers_every_type_a_document_provider_reports_for_the_extension() {
        let offered = |extension| chooser_intent(&request(FileChooserMode::Open { multiple: false }, vec![extension], None)).mime_types;
        for (extension, reported) in [
            ("psd", "image/x-photoshop"), ("psd", "image/vnd.adobe.photoshop"), ("psd", "image/photoshop"), ("psd", "image/psd"),
            ("psd", "application/photoshop"), ("psd", "application/x-photoshop"), ("psd", "application/psd"),
            ("psd", "application/octet-stream"), ("PSB", "application/octet-stream"), ("psb", "image/x-photoshop"),
            ("clip", "application/octet-stream"), ("clip", "application/x-clip-studio-paint"),
            ("procreate", "application/octet-stream"), ("procreate", "application/zip"), ("procreate", "application/x-procreate"),
            ("bmp", "image/x-ms-bmp"), ("heic", "image/heic"), ("hif", "image/heif"), ("jpe", "image/jpeg"), ("jfif", "image/jpeg"),
            ("dib", "image/bmp"), ("dib", "image/x-ms-bmp"), ("dib", "image/x-bmp"), ("dib", "application/octet-stream"),
            ("exr", "image/x-exr"), ("exr", "application/octet-stream"), ("icc", "application/octet-stream"),
            ("tga", "image/x-tga"), ("tga", "image/tga"), ("tga", "image/x-targa"), ("tga", "application/octet-stream"),
        ] {
            assert!(offered(extension).contains(&reported), "{extension} reported as {reported} is not offered: {:?}", offered(extension));
        }
        let created = |extension| chooser_intent(&request(FileChooserMode::Save { name: format!("Drawing.{extension}") }, vec![extension], None)).mime_types;
        assert_eq!(created("psd"), ["image/vnd.adobe.photoshop"]);
        assert_eq!(created("psb"), ["application/octet-stream"], "a type Android names .psd would rename the file");
    }

    #[test]
    fn mob_1_clipboard_fields_become_the_accepted_payload_and_only_this_app_s_payload_is_trusted() {
        let field = |text: &str| Some(text.to_owned());
        let fields = [field("application/x-capy-clip"), field(&to_hex(b"nonce-7")),
            field("image/png"), None, field("content://art.capycanvas.gpu.ctkclipboard/7.png"), field("7.png"),
            field("text/plain"), field("caption"), None, None,
            field("image/jpeg"), None, field("content://media/external/images/9"), field("photo.jpg")];
        let contents = clip_contents(&fields);
        assert_eq!(contents.app, Some(("application/x-capy-clip".into(), b"nonce-7".to_vec())));
        let all = DataKinds::APP | DataKinds::PNG | DataKinds::FILES | DataKinds::TEXT;
        let plan = plan_clip_read(clip_contents(&fields), all, Some("application/x-capy-clip"));
        assert_eq!(plan.app.map(|app| (app.media_type, app.bytes.to_vec())), Some(("application/x-capy-clip", b"nonce-7".to_vec())));
        assert_eq!(plan.png_uri.as_deref(), Some("content://art.capycanvas.gpu.ctkclipboard/7.png"));
        assert_eq!(plan.text.as_deref(), Some("caption"));
        assert_eq!(plan.files, [("content://media/external/images/9".to_owned(), "photo.jpg".to_owned())]);
        let foreign = plan_clip_read(clip_contents(&fields), all, None);
        assert!(foreign.app.is_none(), "another app's payload type is never trusted");
        let pictures = plan_clip_read(clip_contents(&fields), DataKinds::FILES, Some("application/x-capy-clip"));
        assert_eq!((pictures.png_uri, pictures.text, pictures.files.len()), (None, None, 2), "a PNG is a file when PNG is not accepted");
        assert_eq!(clip_kinds(&["text/plain", "image/png"], true), DataKinds::APP | DataKinds::TEXT | DataKinds::PNG);
        assert_eq!(clip_kinds(&["text/uri-list"], false), DataKinds::FILES);
        assert!(clip_contents(&[field("x"), field("zz")]).app.is_none());
    }

    #[test]
    fn a_20_a_locale_change_replaces_only_the_languages() {
        let current = SystemSettings { dark: Some(true), languages: vec!["en-US".into()], ..SystemSettings::default() };
        let next = with_languages(&current, crate::locale_tags("ja-JP,en-US"));
        assert_eq!(next, SystemSettings { dark: Some(true), languages: vec!["ja-JP".into(), "en-US".into()], ..SystemSettings::default() });
    }

    #[test]
    fn android_touch_settings_normalize_once_and_preserve_unrelated_settings() {
        let initial = with_touch_settings(
            &SystemSettings { dark: Some(true), languages: vec!["en-US".into()], ..SystemSettings::default() },
            normalize_touch_settings(21.0, 2.5, 400, 300),
        );
        assert_eq!(initial.dark, Some(true));
        assert_eq!(initial.languages, vec!["en-US".to_owned()]);
        assert!((initial.touch_slop_pt.unwrap() - 8.4).abs() < 1e-5);
        assert_eq!((initial.long_press_ms, initial.double_tap_ms), (Some(400), Some(300)));

        let logical = ctk::GesturePolicy::resolve(
            initial.touch_slop_pt, initial.drag_threshold, initial.long_press_ms, initial.double_tap_ms, 1.0,
        );
        assert!((logical.slop - 8.4).abs() < 1e-5);
        assert!((logical.scaled(2.5).slop - 21.0).abs() < 1e-4);

        let a11y = with_touch_settings(&initial, normalize_touch_settings(24.0, 3.0, 2500, 450));
        assert_eq!(a11y.languages, vec!["en-US".to_owned()]);
        assert!((a11y.touch_slop_pt.unwrap() - 8.0).abs() < 1e-5);
        assert_eq!((a11y.long_press_ms, a11y.double_tap_ms), (Some(2500), Some(450)));

        let localized = with_languages(&a11y, crate::locale_tags("ja-JP"));
        assert_eq!((localized.long_press_ms, localized.double_tap_ms), (Some(2500), Some(450)));
        assert!((localized.touch_slop_pt.unwrap() - 8.0).abs() < 1e-5);

        let invalid = normalize_touch_settings(21.0, 0.0, 0, 39);
        assert_eq!(invalid, TouchSettingsSnapshot::default());
        let fallback = ctk::GesturePolicy::resolve(
            invalid.touch_slop_pt, None, invalid.long_press_ms, invalid.double_tap_ms, 1.0,
        );
        assert_eq!(fallback, ctk::GesturePolicy::logical(1.0));
    }

    #[test]
    fn android_night_mode_reaches_initial_and_updated_system_settings() {
        const UI_MODE_TYPE_NORMAL: i32 = 0x01;
        assert_eq!(dark_from_ui_mode(UI_MODE_TYPE_NORMAL | UI_MODE_NIGHT_YES), Some(true));
        assert_eq!(dark_from_ui_mode(UI_MODE_TYPE_NORMAL | UI_MODE_NIGHT_NO), Some(false));
        assert_eq!(dark_from_ui_mode(UI_MODE_TYPE_NORMAL), None);

        let touch = normalize_touch_settings(21.0, 2.5, 400, 300);
        let launched = initial_system_settings(
            crate::locale_tags("en-US"),
            touch,
            dark_from_ui_mode(UI_MODE_TYPE_NORMAL | UI_MODE_NIGHT_YES),
        );
        assert_eq!(launched.dark, Some(true));
        assert_eq!(launched.languages, vec!["en-US".to_owned()]);
        assert_eq!(launched.long_press_ms, Some(400));

        let day = with_dark(&launched, dark_from_ui_mode(UI_MODE_TYPE_NORMAL | UI_MODE_NIGHT_NO));
        assert_eq!(day.dark, Some(false));
        assert_eq!(day.languages, launched.languages);
        assert_eq!(day.touch_slop_pt, launched.touch_slop_pt);

        let night = with_dark(&day, dark_from_ui_mode(UI_MODE_TYPE_NORMAL | UI_MODE_NIGHT_YES));
        assert_eq!(night.dark, Some(true));
        assert_eq!(with_languages(&night, crate::locale_tags("fr-FR")).dark, Some(true));
    }

    #[test]
    fn android_shell_forwards_ui_mode_at_launch_resume_and_configuration_change() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/layer-android/gpu/src/main");
        let shell_src = std::fs::read_to_string(root.join("java/art/capycanvas/ctk/CtkShell.kt")).expect("read CtkShell.kt");
        let activity_src = std::fs::read_to_string(root.join("java/art/capycanvas/gpu/GpuActivity.kt")).expect("read GpuActivity.kt");
        let manifest_src = std::fs::read_to_string(root.join("AndroidManifest.xml")).expect("read AndroidManifest.xml");

        assert!(manifest_src.contains("uiMode"), "AndroidManifest must handle uiMode configuration changes");
        assert!(activity_src.contains("CtkShell.configurationChanged(newConfig)"), "GpuActivity must pass newConfig to CtkShell.configurationChanged");
        assert!(shell_src.contains("nativeAppearance("), "CtkShell must forward uiMode via nativeAppearance");
        assert!(shell_src.contains("config.uiMode"), "CtkShell must read Configuration.uiMode");
        assert!(shell_src.matches("reportAppearance(").count() >= 5, "CtkShell must report appearance on attach, surface create/change, resume, and configurationChanged");
    }

    struct TestFile(&'static str);

    impl ctk_runtime::services::PlatformFile for TestFile {
        fn name(&self) -> &str { "" }
        fn uri(&self) -> &str { self.0 }
        fn local_path(&self) -> Option<&std::path::Path> { None }
        fn read(&self) -> std::io::Result<Box<dyn ctk_runtime::services::ReadSeek>> { Err(std::io::ErrorKind::Unsupported.into()) }
        fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { Err(std::io::ErrorKind::Unsupported.into()) }
    }
}
