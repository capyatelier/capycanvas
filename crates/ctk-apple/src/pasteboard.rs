#[cfg_attr(not(target_os = "ios"), allow(unused_imports))]
use crate::services::{FILE_URL_TYPE, IMAGE_TYPE, PNG_TYPE, SVG_MIME_TYPE, SVG_TYPE, TEXT_TYPE};
#[cfg_attr(not(target_os = "ios"), allow(unused_imports))]
use ctk_runtime::services::{AppData, Completion, DataKinds, DataPayload, FileHandle};
#[cfg_attr(not(target_os = "ios"), allow(unused_imports))]
use std::sync::{Arc, Mutex};

#[cfg(target_vendor = "apple")]
use ctk_runtime::services::ServiceError;
#[cfg(target_vendor = "apple")]
use objc2::rc::Retained;
#[cfg(target_vendor = "apple")]
use objc2_foundation::{NSData, NSString};

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
const TEXT_UTIS: [&str; 4] = [TEXT_TYPE, "public.plain-text", "public.utf16-plain-text", "public.text"];
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
const SVG_UTIS: [&str; 2] = [SVG_TYPE, SVG_MIME_TYPE];

#[cfg(target_vendor = "apple")]
fn data(bytes: &[u8]) -> Retained<NSData> { NSData::with_bytes(bytes) }

#[cfg(target_vendor = "apple")]
fn entries(payload: &DataPayload) -> Vec<(String, Retained<NSData>)> {
    payload.text.as_deref().map(|text| (TEXT_TYPE.to_owned(), data(text.as_bytes()))).into_iter()
        .chain(payload.png.as_ref().map(|png| (PNG_TYPE.to_owned(), data(png))))
        .chain(payload.app.as_ref().map(|app| (app.media_type.to_owned(), data(&app.bytes))))
        .collect()
}

#[cfg(target_os = "macos")]
fn payload(accept: DataKinds, app: Option<&'static str>, read: impl Fn(&str) -> Option<Vec<u8>>, file_urls: impl FnOnce() -> Vec<String>) -> Option<DataPayload> {
    let wanted = |kind| accept.contains(kind);
    let payload = DataPayload {
        text: wanted(DataKinds::TEXT).then(|| read(TEXT_TYPE)).flatten().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        png: wanted(DataKinds::PNG).then(|| read(PNG_TYPE)).flatten().map(Into::into),
        svg: wanted(DataKinds::SVG).then(|| read(SVG_TYPE).or_else(|| read(SVG_MIME_TYPE))).flatten().map(Into::into),
        files: if wanted(DataKinds::FILES) { file_urls().iter().filter_map(|url| crate::drop::file(url)).collect() } else { Vec::new() },
        app: app.filter(|_| wanted(DataKinds::APP)).and_then(|media_type| Some(AppData { media_type, bytes: read(media_type)?.into() })),
    };
    (!payload.kinds().is_empty()).then_some(payload)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn decode_paste_text(bytes: &[u8], uti: &str) -> String {
    let decode_utf16 = |slice: &[u8], big_endian: bool| -> String {
        let units: Vec<u16> = slice.as_chunks::<2>().0.iter()
            .map(|&pair| if big_endian { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, false);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, true);
    }
    if uti.contains("utf16") {
        return decode_utf16(bytes, false);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn filter_payload(payload: DataPayload, accept: DataKinds) -> Option<DataPayload> {
    let filtered = DataPayload {
        text: accept.contains(DataKinds::TEXT).then_some(payload.text).flatten(),
        png: accept.contains(DataKinds::PNG).then_some(payload.png).flatten(),
        svg: accept.contains(DataKinds::SVG).then_some(payload.svg).flatten(),
        files: if accept.contains(DataKinds::FILES) { payload.files } else { Vec::new() },
        app: accept.contains(DataKinds::APP).then_some(payload.app).flatten(),
    };
    (!filtered.kinds().is_empty()).then_some(filtered)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderLoad {
    App(&'static str),
    Text(&'static str),
    Png,
    Svg(&'static str),
    ImageFile(usize),
    File(&'static str, usize),
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn plan_provider_loads(
    provider_count: usize,
    accept: DataKinds,
    app: Option<&'static str>,
    has_type: impl Fn(usize, &str) -> bool,
) -> (Vec<(usize, ProviderLoad)>, usize) {
    let wanted = |kind| accept.contains(kind);
    let (mut tasks, mut file_slots) = (Vec::new(), 0usize);
    let (mut got_app, mut got_text, mut got_png, mut got_svg) = (false, false, false, false);
    for index in 0..provider_count {
        if wanted(DataKinds::APP) && !got_app
            && let Some(media_type) = app
            && has_type(index, media_type)
        {
            tasks.push((index, ProviderLoad::App(media_type)));
            got_app = true;
        }
        if wanted(DataKinds::TEXT) && !got_text
            && let Some(&uti) = TEXT_UTIS.iter().find(|&&uti| has_type(index, uti))
        {
            tasks.push((index, ProviderLoad::Text(uti)));
            got_text = true;
        }
        if wanted(DataKinds::SVG) && !got_svg
            && let Some(&uti) = SVG_UTIS.iter().find(|&&uti| has_type(index, uti))
        {
            tasks.push((index, ProviderLoad::Svg(uti)));
            got_svg = true;
        } else if wanted(DataKinds::PNG) && !got_png && has_type(index, PNG_TYPE) {
            tasks.push((index, ProviderLoad::Png));
            got_png = true;
        } else if wanted(DataKinds::FILES) && has_type(index, IMAGE_TYPE) {
            tasks.push((index, ProviderLoad::ImageFile(file_slots)));
            file_slots += 1;
        } else if wanted(DataKinds::FILES) && has_type(index, FILE_URL_TYPE) {
            let uti = if has_type(index, crate::drop::DROPPED_DATA) { crate::drop::DROPPED_DATA } else { FILE_URL_TYPE };
            tasks.push((index, ProviderLoad::File(uti, file_slots)));
            file_slots += 1;
        }
    }
    (tasks, file_slots)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn offered_kinds(
    provider_count: usize,
    app: Option<&'static str>,
    has_type: impl Fn(usize, &str) -> bool,
) -> DataKinds {
    let all = DataKinds::TEXT | DataKinds::PNG | DataKinds::SVG | DataKinds::FILES | DataKinds::APP;
    let (tasks, _) = plan_provider_loads(provider_count, all, app, has_type);
    tasks.into_iter().fold(DataKinds::empty(), |kinds, (_, task)| {
        kinds | match task {
            ProviderLoad::App(_) => DataKinds::APP,
            ProviderLoad::Text(_) => DataKinds::TEXT,
            ProviderLoad::Png => DataKinds::PNG,
            ProviderLoad::Svg(_) => DataKinds::SVG,
            ProviderLoad::ImageFile(_) | ProviderLoad::File(_, _) => DataKinds::FILES,
        }
    })
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
struct StagedPaste {
    change_count: isize,
    pending: usize,
    text: Option<String>,
    png: Option<std::sync::Arc<[u8]>>,
    svg: Option<std::sync::Arc<[u8]>>,
    app: Option<AppData>,
    files: Vec<Option<FileHandle>>,
    waiter: Option<(DataKinds, Completion<Option<DataPayload>>)>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Default)]
struct StagedPasteSlot(Option<Arc<Mutex<StagedPaste>>>);

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl StagedPasteSlot {
    fn stage(&mut self, staged: Arc<Mutex<StagedPaste>>) {
        self.0 = Some(staged);
    }

    fn clear(&mut self) {
        self.0 = None;
    }

    fn take_matching(&mut self, change_count: impl FnOnce() -> isize) -> Option<Arc<Mutex<StagedPaste>>> {
        self.0.take().filter(|staged| staged.lock().unwrap().matches(change_count()))
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
type PasteDelivery = (Completion<Option<DataPayload>>, Option<DataPayload>);

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl StagedPaste {
    fn new(change_count: isize, pending: usize, file_slots: usize) -> Self {
        Self {
            change_count,
            pending,
            text: None,
            png: None,
            svg: None,
            app: None,
            files: vec![None; file_slots],
            waiter: None,
        }
    }

    fn matches(&self, change_count: isize) -> bool {
        self.change_count == change_count
    }

    fn attach(&mut self, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Option<PasteDelivery> {
        if self.pending == 0 {
            return Some((done, self.take_payload(accept)));
        }
        self.waiter = Some((accept, done));
        None
    }

    fn set_app(&mut self, media_type: &'static str, bytes: Option<Vec<u8>>) -> Option<PasteDelivery> {
        if let Some(bytes) = bytes {
            self.app = Some(AppData { media_type, bytes: bytes.into() });
        }
        self.complete_one()
    }

    fn set_text(&mut self, text: Option<String>) -> Option<PasteDelivery> {
        if self.text.is_none() {
            self.text = text;
        }
        self.complete_one()
    }

    fn set_png(&mut self, bytes: Option<Vec<u8>>) -> Option<PasteDelivery> {
        if self.png.is_none() {
            self.png = bytes.map(Into::into);
        }
        self.complete_one()
    }

    fn set_svg(&mut self, bytes: Option<Vec<u8>>) -> Option<PasteDelivery> {
        if self.svg.is_none() {
            self.svg = bytes.map(Into::into);
        }
        self.complete_one()
    }

    fn set_file(&mut self, slot: usize, file: Option<FileHandle>) -> Option<PasteDelivery> {
        if let Some(entry) = self.files.get_mut(slot) {
            *entry = file;
        }
        self.complete_one()
    }

    fn complete_one(&mut self) -> Option<PasteDelivery> {
        self.pending = self.pending.saturating_sub(1);
        if self.pending > 0 {
            return None;
        }
        let (accept, done) = self.waiter.take()?;
        Some((done, self.take_payload(accept)))
    }

    fn take_payload(&mut self, accept: DataKinds) -> Option<DataPayload> {
        let payload = DataPayload {
            text: self.text.take(),
            png: self.png.take(),
            svg: self.svg.take(),
            files: std::mem::take(&mut self.files).into_iter().flatten().collect(),
            app: self.app.take(),
        };
        filter_payload(payload, accept)
    }
}

#[cfg(target_os = "macos")]
mod board {
    use super::*;
    use objc2_app_kit::NSPasteboard;

    pub(crate) fn types() -> Vec<String> {
        NSPasteboard::generalPasteboard().types().map_or_else(Vec::new, |types| types.iter().map(|kind| kind.to_string()).collect())
    }

    pub(crate) fn read(accept: DataKinds, app: Option<&'static str>) -> Option<DataPayload> {
        let board = NSPasteboard::generalPasteboard();
        payload(
            accept,
            app,
            |kind| {
                board.dataForType(&NSString::from_str(kind)).map(|data| data.to_vec()).or_else(|| {
                    (kind == TEXT_TYPE)
                        .then(|| board.stringForType(&NSString::from_str(TEXT_TYPE)).map(|text| text.to_string().into_bytes()))
                        .flatten()
                })
            },
            || {
                board.pasteboardItems().map_or_else(Vec::new, |items| items.iter()
                    .filter_map(|item| item.stringForType(&NSString::from_str(FILE_URL_TYPE)).map(|url| url.to_string())).collect())
            },
        )
    }

    pub(crate) fn write(payload: &DataPayload) -> Result<(), ServiceError> {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        for (kind, data) in entries(payload) {
            if !board.setData_forType(Some(&data), &NSString::from_str(&kind)) {
                return Err(ServiceError::Failed("The clipboard refused the copy".into()));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "ios")]
mod board {
    use super::*;
    use block2::RcBlock;
    use ctk_runtime::services::complete_on_worker;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSItemProvider, NSURL};
    use objc2_ui_kit::UIPasteboard;

    static SYSTEM_PASTE: Mutex<StagedPasteSlot> = Mutex::new(StagedPasteSlot(None));

    fn provider_has_type(provider: &NSItemProvider, kind: &str) -> bool {
        let wanted = NSString::from_str(kind);
        provider.hasItemConformingToTypeIdentifier(&wanted)
            || provider.registeredTypeIdentifiers().iter().any(|id| id.to_string() == kind)
    }

    fn item_conforms_to(types: &NSArray<NSString>, wanted: &str) -> bool {
        if types.iter().any(|id| id.to_string() == wanted) {
            return true;
        }
        let Some(uttype_class) = objc2::runtime::AnyClass::get(c"UTType") else { return false };
        let target: Option<Retained<AnyObject>> = unsafe {
            objc2::msg_send![uttype_class, typeWithIdentifier: &*NSString::from_str(wanted)]
        };
        let Some(target) = target else { return false };
        types.iter().any(|id| {
            let offered: Option<Retained<AnyObject>> = unsafe {
                objc2::msg_send![uttype_class, typeWithIdentifier: &*id]
            };
            offered.is_some_and(|offered| unsafe { objc2::msg_send![&*offered, conformsToType: &*target] })
        })
    }

    pub(crate) fn kinds(app: Option<&'static str>) -> DataKinds {
        let board = UIPasteboard::generalPasteboard();
        let Some(items) = board.pasteboardTypesForItemSet(None) else {
            return DataKinds::empty();
        };
        offered_kinds(items.count(), app, |index, kind| {
            let item = items.objectAtIndex(index);
            item_conforms_to(&item, kind)
        })
    }

    pub(crate) fn can_paste(accept: DataKinds, app: Option<&'static str>) -> bool {
        !kinds(app).intersection(accept).is_empty()
    }

    fn deliver(delivery: Option<PasteDelivery>) {
        if let Some((done, payload)) = delivery {
            done(Ok(payload));
        }
    }

    fn start_loads(
        providers: &NSArray<NSItemProvider>,
        tasks: Vec<(usize, ProviderLoad)>,
        staged: &Arc<Mutex<StagedPaste>>,
    ) {
        let providers: Vec<Retained<NSItemProvider>> = providers.iter().collect();
        for (index, task) in tasks {
            let Some(provider) = providers.get(index) else {
                let delivery = staged.lock().unwrap().complete_one();
                deliver(delivery);
                continue;
            };
            let staged = Arc::clone(staged);
            match task {
                ProviderLoad::App(media_type) => {
                    let block = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                        let bytes = unsafe { data.as_ref() }.map(|data| data.to_vec());
                        let delivery = staged.lock().unwrap().set_app(media_type, bytes);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadDataRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(media_type), &block) };
                }
                ProviderLoad::Text(uti) => {
                    let block = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                        let text = unsafe { data.as_ref() }.map(|data| decode_paste_text(&data.to_vec(), uti));
                        let delivery = staged.lock().unwrap().set_text(text);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadDataRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(uti), &block) };
                }
                ProviderLoad::Png => {
                    let block = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                        let bytes = unsafe { data.as_ref() }.map(|data| data.to_vec());
                        let delivery = staged.lock().unwrap().set_png(bytes);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadDataRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(PNG_TYPE), &block) };
                }
                ProviderLoad::Svg(uti) => {
                    let block = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                        let bytes = unsafe { data.as_ref() }.map(|data| data.to_vec());
                        let delivery = staged.lock().unwrap().set_svg(bytes);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadDataRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(uti), &block) };
                }
                ProviderLoad::ImageFile(slot) => {
                    let suggested = provider.suggestedName().map(|name| name.to_string());
                    let block = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
                        let file = unsafe { url.as_ref() }
                            .and_then(|url| url.path())
                            .and_then(|path| crate::services::keep_photo(std::path::Path::new(&path.to_string()), suggested.as_deref()).ok());
                        let delivery = staged.lock().unwrap().set_file(slot, file);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(IMAGE_TYPE), &block) };
                }
                ProviderLoad::File(uti, slot) => {
                    let suggested = provider.suggestedName().map(|name| name.to_string());
                    let block = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
                        let file = unsafe { url.as_ref() }
                            .and_then(|url| url.path())
                            .and_then(|path| crate::services::keep_photo(std::path::Path::new(&path.to_string()), suggested.as_deref()).ok());
                        let delivery = staged.lock().unwrap().set_file(slot, file);
                        deliver(delivery);
                    });
                    let _ = unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&NSString::from_str(uti), &block) };
                }
            }
        }
    }

    pub(crate) fn clear_system_paste() {
        SYSTEM_PASTE.lock().unwrap().clear();
    }

    pub(crate) fn begin_system_paste(accept: DataKinds, app: Option<&'static str>) {
        let board = UIPasteboard::generalPasteboard();
        let change_count = unsafe { board.changeCount() };
        let providers = unsafe { board.itemProviders() };
        let (tasks, file_slots) = plan_provider_loads(providers.count(), accept, app, |index, kind| {
            let provider = providers.objectAtIndex(index);
            provider_has_type(&provider, kind)
        });
        let staged = Arc::new(Mutex::new(StagedPaste::new(change_count, tasks.len(), file_slots)));
        SYSTEM_PASTE.lock().unwrap().stage(Arc::clone(&staged));
        if !tasks.is_empty() {
            start_loads(&providers, tasks, &staged);
        }
    }

    pub(crate) fn read_async(accept: DataKinds, app: Option<&'static str>, done: Completion<Option<DataPayload>>) {
        let staged = SYSTEM_PASTE.lock().unwrap().take_matching(|| unsafe {
            UIPasteboard::generalPasteboard().changeCount()
        });
        if let Some(staged) = staged {
            let immediate = staged.lock().unwrap().attach(accept, done);
            if let Some((done, payload)) = immediate {
                complete_on_worker(done, move || Ok(payload));
            }
            return;
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            let board = UIPasteboard::generalPasteboard();
            let change_count = unsafe { board.changeCount() };
            let providers = unsafe { board.itemProviders() };
            let (tasks, file_slots) = plan_provider_loads(providers.count(), accept, app, |index, kind| {
                let provider = providers.objectAtIndex(index);
                provider_has_type(&provider, kind)
            });
            if tasks.is_empty() {
                complete_on_worker(done, || Ok(None));
                return;
            }
            let staged = Arc::new(Mutex::new(StagedPaste::new(change_count, tasks.len(), file_slots)));
            let _ = staged.lock().unwrap().attach(accept, done);
            start_loads(&providers, tasks, &staged);
        });
    }

    pub(crate) fn write(payload: &DataPayload) -> Result<(), ServiceError> {
        let (kinds, values): (Vec<_>, Vec<_>) = entries(payload).into_iter()
            .map(|(kind, data)| (NSString::from_str(&kind), Retained::into_super(Retained::into_super(data)) as Retained<AnyObject>)).unzip();
        let keys: Vec<&NSString> = kinds.iter().map(|kind| &**kind).collect();
        let item = NSDictionary::from_retained_objects(&keys, &values);
        unsafe { UIPasteboard::generalPasteboard().setItems(&NSArray::from_retained_slice(&[item])) };
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use board::{read, types, write};
#[cfg(target_os = "ios")]
pub(crate) use board::{begin_system_paste, can_paste, clear_system_paste, kinds, read_async, write};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn paste_text_decoder_handles_utf8_boms_and_utf16_encodings() {
        assert_eq!(decode_paste_text("한글 言葉山川".as_bytes(), TEXT_TYPE), "한글 言葉山川");
        assert_eq!(decode_paste_text(&[0xEF, 0xBB, 0xBF, b'o', b'k'], "public.plain-text"), "ok");
        let utf16le: Vec<u8> = [0xFEFFu16].into_iter()
            .chain("한글 言葉".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_paste_text(&utf16le, "public.plain-text"), "한글 言葉");
        let utf16be: Vec<u8> = [0xFEFFu16].into_iter()
            .chain("山川".encode_utf16())
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(decode_paste_text(&utf16be, "public.text"), "山川");
        let raw_utf16le: Vec<u8> = "hi".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode_paste_text(&raw_utf16le, "public.utf16-plain-text"), "hi");
    }

    #[test]
    fn provider_load_plan_selects_app_text_png_heic_and_files_without_duplicating_png() {
        let clip = Some("application/x-capycanvas-clip");
        let items: &[&[&str]] = &[&["application/x-capycanvas-clip", PNG_TYPE, IMAGE_TYPE]];
        let (tasks, slots) = plan_provider_loads(items.len(), DataKinds::APP | DataKinds::PNG | DataKinds::FILES, clip, |i, k| items[i].contains(&k));
        assert_eq!((tasks, slots), (vec![(0, ProviderLoad::App("application/x-capycanvas-clip")), (0, ProviderLoad::Png)], 0));

        let photos: &[&[&str]] = &[&["public.heic", IMAGE_TYPE], &[PNG_TYPE, IMAGE_TYPE]];
        let (tasks, slots) = plan_provider_loads(photos.len(), DataKinds::APP | DataKinds::PNG | DataKinds::FILES, clip, |i, k| photos[i].contains(&k));
        assert_eq!((tasks, slots), (vec![(0, ProviderLoad::ImageFile(0)), (1, ProviderLoad::Png)], 1));

        let two_pngs: &[&[&str]] = &[&[PNG_TYPE, IMAGE_TYPE], &[PNG_TYPE, IMAGE_TYPE]];
        let (tasks, slots) = plan_provider_loads(two_pngs.len(), DataKinds::PNG | DataKinds::FILES, None, |i, k| two_pngs[i].contains(&k));
        assert_eq!((tasks, slots), (vec![(0, ProviderLoad::Png), (1, ProviderLoad::ImageFile(0))], 1));

        let text_item: &[&[&str]] = &[&[TEXT_TYPE, "public.plain-text"]];
        let (tasks, slots) = plan_provider_loads(text_item.len(), DataKinds::TEXT, None, |i, k| text_item[i].contains(&k));
        assert_eq!((tasks, slots), (vec![(0, ProviderLoad::Text(TEXT_TYPE))], 0));

        let file_item: &[&[&str]] = &[&[FILE_URL_TYPE, crate::drop::DROPPED_DATA]];
        let (tasks, slots) = plan_provider_loads(file_item.len(), DataKinds::FILES, None, |i, k| file_item[i].contains(&k));
        assert_eq!((tasks, slots), (vec![(0, ProviderLoad::File(crate::drop::DROPPED_DATA, 0))], 1));
    }

    #[test]
    fn offered_kinds_matches_provider_load_plan_for_links_heic_png_clip_and_empty() {
        let clip = Some("application/x-capycanvas-clip");
        let check = |items: &[&[&str]], app| {
            offered_kinds(items.len(), app, |i, kind| {
                items[i].iter().any(|&offered| {
                    offered == kind
                        || (kind == IMAGE_TYPE && matches!(offered, "public.heic" | "public.jpeg" | "public.png"))
                        || (kind == "public.plain-text" && offered == TEXT_TYPE)
                        || (kind == "public.text" && matches!(offered, "public.utf8-plain-text" | "public.plain-text"))
                })
            })
        };
        assert_eq!(check(&[&["public.url", TEXT_TYPE]], clip), DataKinds::TEXT);
        assert_eq!(check(&[&["public.url"]], clip), DataKinds::empty());
        assert_eq!(check(&[&["public.heic"]], clip), DataKinds::FILES);
        assert_eq!(check(&[&[PNG_TYPE, TEXT_TYPE]], clip), DataKinds::PNG | DataKinds::TEXT);
        assert_eq!(check(&[&["application/x-capycanvas-clip", PNG_TYPE]], clip), DataKinds::APP | DataKinds::PNG);
        assert_eq!(check(&[], clip), DataKinds::empty());
    }

    #[test]
    fn staged_paste_delivers_whether_provider_finishes_before_or_after_read_clipboard_attaches() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = |received: &Arc<Mutex<Vec<Option<DataPayload>>>>| -> Completion<Option<DataPayload>> {
            let received = Arc::clone(received);
            Box::new(move |result| received.lock().unwrap().push(result.unwrap()))
        };

        let mut ready_first = StagedPaste::new(7, 1, 0);
        assert!(ready_first.set_text(Some("한글 言葉山川".into())).is_none());
        let (done, payload) = ready_first.attach(DataKinds::TEXT, sink(&received)).unwrap();
        done(Ok(payload));
        assert_eq!(received.lock().unwrap().pop().flatten().and_then(|p| p.text).as_deref(), Some("한글 言葉山川"));

        let mut attach_first = StagedPaste::new(8, 2, 2);
        assert!(attach_first.attach(DataKinds::FILES, sink(&received)).is_none());
        assert!(attach_first.set_file(1, Some(FileHandle::local("/tmp/second.heic"))).is_none());
        let (done, payload) = attach_first.set_file(0, Some(FileHandle::local("/tmp/first.png"))).unwrap();
        done(Ok(payload));
        let files: Vec<String> = received.lock().unwrap().pop().flatten().unwrap().files.into_iter().map(|f| f.name().to_owned()).collect();
        assert_eq!(files, ["first.png", "second.heic"]);

        let mut wrong_kind = StagedPaste::new(9, 1, 0);
        assert!(wrong_kind.set_text(Some("not an image".into())).is_none());
        let (done, payload) = wrong_kind.attach(DataKinds::PNG | DataKinds::FILES, sink(&received)).unwrap();
        done(Ok(payload));
        assert!(received.lock().unwrap().pop().unwrap().is_none());

        let mut denied = StagedPaste::new(10, 1, 0);
        assert!(denied.attach(DataKinds::PNG, sink(&received)).is_none());
        let (done, payload) = denied.set_png(None).unwrap();
        done(Ok(payload));
        assert!(received.lock().unwrap().pop().unwrap().is_none());

        let mut slot = StagedPasteSlot::default();
        slot.stage(Arc::new(Mutex::new(StagedPaste::new(11, 0, 0))));
        assert!(slot.take_matching(|| 11).is_some());
        assert!(slot.take_matching(|| 11).is_none());

        slot.stage(Arc::new(Mutex::new(StagedPaste::new(11, 0, 0))));
        assert!(slot.take_matching(|| 12).is_none());
        assert!(slot.take_matching(|| 11).is_none());

        slot.stage(Arc::new(Mutex::new(StagedPaste::new(11, 0, 0))));
        slot.clear();
        assert!(slot.take_matching(|| 11).is_none());
    }
}
