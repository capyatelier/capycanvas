use crate::{capy_app::{font_picture_key, font_picture_pool}, owner::OwnerSender, owner_state::OwnerMsg, pixel_work::premultiply_rgba8};
use ctk_runtime::{platform::{JobLane, Outcome, WorkerLane}, state::CompMsg};
use layer_host::{DeviceFonts, DeviceList, FontStore, PackagedFiles};
use layer_render::CanvasRenderer;
use layer_ui_app::{FontPictureDemand, FontPictureShown};
use layer_ui::{UiSession, font_files::{EAST_ASIAN_FONT_FILE, FontData, FontPlace, LibraryFonts, font_digest, unpack_font}, font_pictures::{FontPicture, FontPictureReply, draw_font_picture}, fonts::{FontPreview, KnownFonts}};
use std::{collections::HashSet, sync::Arc};

const SETTLED_NS: u64 = 120_000_000;

fn ready_made_picture(preview: &FontPreview) -> Option<&'static [u8]> {
    if preview.script.is_some() { return None; }
    let pictures: &[(&str, &'static [u8])] = include!(concat!(env!("OUT_DIR"), "/font_previews.rs"));
    pictures.iter().find_map(|(id, bytes)| (*id == &*preview.pick.font).then_some(*bytes))
}

fn decode_ready_made(previews: Vec<FontPreview>) -> Vec<(FontPreview, FontPicture)> {
    previews.into_iter().filter_map(|preview| {
        let (extent, rgba) = layer_color::photo::decode_rgba8_webp(ready_made_picture(&preview)?).ok()?;
        Some((preview, FontPicture { extent, alpha: rgba.as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect() }))
    }).collect()
}

pub(crate) fn hex(digest: &[u8]) -> String { digest.iter().map(|byte| format!("{byte:02x}")).collect() }

fn digest_of(id: &str) -> Option<[u8; 32]> {
    let mut digest = [0; 32];
    if id.len() != 64 { return None; }
    for (at, byte) in digest.iter_mut().enumerate() { *byte = u8::from_str_radix(id.get(2 * at..2 * at + 2)?, 16).ok()?; }
    Some(digest)
}

#[derive(Clone)]
pub(crate) struct FontShop { pub fonts: Arc<LibraryFonts>, pub store: Option<FontStore>, pub device: Option<DeviceFonts>, pub worker: Option<WorkerLane>, pub packaged: Option<PackagedFiles> }

impl FontShop {
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        let fonts = Arc::new(LibraryFonts::new(layer_ui_kit::UI_FONT.fallbacks[0]));
        fonts.expect_fonts();
        Self { fonts, store: None, device: None, worker: None, packaged: None }
    }

    pub fn new(services: &dyn crate::HostServices, worker: Option<WorkerLane>) -> Self {
        let library = if cfg!(target_arch = "wasm32") { LibraryFonts::with_packaged_menu_font() } else { LibraryFonts::new(layer_ui_kit::UI_FONT.fallbacks[0]) };
        let fonts = Arc::new(library.with_last_resort(layer_ui_kit::UI_FONT.faces[0]));
        fonts.expect_fonts();
        Self { fonts, store: services.font_store().ok().flatten(), device: services.device_fonts(), worker, packaged: services.packaged_files() }
    }

    async fn call(&self, job: fn(Vec<u8>) -> Result<Vec<u8>, String>, input: Vec<u8>) -> Option<Vec<u8>> {
        match self.worker.as_ref() {
            Some(worker) => match worker.call(job, input).await {
                Outcome::Done(output) => Some(output),
                Outcome::Cancelled | Outcome::Failed(_) => None,
            },
            None => job(input).ok(),
        }
    }

    pub async fn with_fonts<T, E>(&self, lacks_fonts: impl Fn(&E) -> bool, mut work: impl FnMut(&LibraryFonts) -> Result<T, E>) -> Result<T, E> {
        let mut read = HashSet::new();
        loop {
            let error = match work(&self.fonts) {
                Err(error) if lacks_fonts(&error) => error,
                done => return done,
            };
            if self.fonts.is_unread() {
                self.read_own().await;
                self.list_device(false).await;
                self.fonts.all_known();
            }
            let files = self.fonts.take_wanted_files();
            if !files.is_empty() && files.iter().all(|file| read.contains(file)) { return Err(error); }
            for file in files {
                let data = self.read(&file.place).await;
                self.fonts.install_file(file.clone(), data);
                read.insert(file);
            }
        }
    }

    async fn with_svg_fonts<T>(&self, work: impl FnMut(&LibraryFonts) -> Result<T, layer_svg::SvgImportError>) -> Result<T, layer_svg::SvgImportError> {
        self.with_fonts(|error| matches!(error, layer_svg::SvgImportError::PendingFonts), work).await
    }

    pub async fn import_svg_bytes(
        &self,
        bytes: &[u8],
        name: &str,
        limits: &layer_svg::SvgImportLimits,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<layer_svg::SvgImportOutcome, layer_svg::SvgImportError> {
        self.with_svg_fonts(|fonts| {
            layer_svg::import_svg_bytes_with_fonts(bytes, name, limits, cancelled, Some(fonts))
        })
        .await
    }

    pub async fn render_svg_source_image(
        &self,
        bytes: &[u8],
        limits: &layer_svg::SvgImportLimits,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Arc<layer_core::color::source::SourceImage>, layer_svg::SvgImportError> {
        self.with_svg_fonts(|fonts| {
            layer_svg::render_svg_source_image(bytes, limits, cancelled, Some(fonts))
        })
        .await
    }

    async fn unpack(&self, name: &str, file: Arc<[u8]>) -> Option<Arc<[u8]>> {
        if name == EAST_ASIAN_FONT_FILE { return Some(file); }
        self.call(unpack_font, file.to_vec()).await.map(Into::into)
    }

    pub async fn read_late(&self, name: &str) -> Option<Arc<[u8]>> {
        let file = self.packaged.as_ref()?.read_late(name).await?;
        Some(self.unpack(name, file).await.unwrap_or_default())
    }

    async fn read(&self, place: &FontPlace) -> Option<FontData> {
        match place {
            FontPlace::Packaged(name) => {
                let file = match &self.packaged { Some(packaged) => packaged.read(name).await.ok(), None => None };
                self.unpack(name, file.or_else(|| checked_in(name).map(Into::into))?).await.map(FontData::from)
            }
            FontPlace::Own(digest) => self.store.as_ref()?.read(&hex(digest)).await.ok().map(FontData::from),
            FontPlace::Device { file, .. } => {
                let bytes = self.device?.read(file).await?;
                let digest = self.call(font_digest, bytes.clone()).await?.try_into().ok()?;
                FontData::of_device(bytes, digest, place)
            }
        }
    }

    async fn read_own(&self) {
        let Some(store) = &self.store else { return };
        for id in store.ids().await {
            if let Some(digest) = digest_of(&id) && let Ok(bytes) = store.read(&id).await { self.fonts.add(bytes.into(), digest); }
        }
    }

    pub async fn list_device(&self, ask: bool) {
        let Some(device) = self.device else { return };
        match device.list(ask).await {
            DeviceList::Fonts(faces) => self.fonts.know_device(faces),
            DeviceList::MustAsk => self.fonts.offer_device(),
        }
    }

    pub async fn add(&self, bytes: Vec<u8>) -> Option<Arc<str>> {
        let bytes: Arc<[u8]> = bytes.into();
        let digest: [u8; 32] = self.call(font_digest, bytes.to_vec()).await?.try_into().ok()?;
        let id = self.fonts.add(bytes.clone(), digest)?;
        if let Some(store) = &self.store { store.add(&hex(&digest), &bytes).await.ok()?; }
        Some(id)
    }
}

#[cfg(all(any(test, debug_assertions), not(target_arch = "wasm32")))]
pub(crate) fn checked_in(name: &str) -> Option<Vec<u8>> {
    std::fs::read(format!("{}/../../assets/{}", env!("CARGO_MANIFEST_DIR"), name.replacen("fonts/", "fonts/library/", 1))).ok()
}
#[cfg(not(all(any(test, debug_assertions), not(target_arch = "wasm32"))))]
fn checked_in(_name: &str) -> Option<Vec<u8>> { None }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Own { Unread, Reading, Known }

pub(crate) struct FontWork {
    owner: OwnerSender,
    files: JobLane,
    lists: JobLane,
    pixels: JobLane,
    shop: FontShop,
    own: Own,
    device_known: bool,
    fetching: bool,
    drawing: bool,
    demand: FontPictureDemand,
    sent: HashSet<(u64, u64)>,
    waiting: HashSet<u64>,
    settled: u64,
    due: Option<u64>,
}

impl FontWork {
    pub fn new(owner: OwnerSender, files: JobLane, lists: JobLane, pixels: JobLane, shop: FontShop) -> Self {
        Self { owner, files, lists, pixels, shop, own: Own::Unread, device_known: false, fetching: false, drawing: false, demand: FontPictureDemand::default(), sent: HashSet::new(), waiting: HashSet::new(), settled: 0, due: None }
    }
    pub fn own_fonts_known(&self) -> bool { self.own == Own::Known }
    pub fn shop(&self) -> FontShop { self.shop.clone() }
    pub fn deadline(&self) -> Option<u64> { self.due }

    pub fn set_demand(&mut self, demand: FontPictureDemand, now: u64) {
        if self.demand.rows.is_empty() { self.shop.fonts.try_again(); }
        if demand.sample != self.demand.sample || demand.width != self.demand.width { self.sent.clear(); }
        if !demand.rows.iter().map(|(preview, _)| preview).eq(self.demand.rows.iter().map(|(preview, _)| preview)) {
            self.shop.fonts.forget_rows();
            self.waiting.clear();
            self.settled = now + SETTLED_NS;
        }
        self.sent.retain(|(id, sample)| demand.rows.iter().any(|(preview, shown)| ctk::hash_key(preview) == *id && match shown {
            None => true,
            Some(FontPictureShown::ReadyMade) => *sample != 0,
            Some(FontPictureShown::Own) => false,
        }));
        self.demand = demand;
        self.due = Some(now);
    }

    pub fn own_fonts_read(&mut self) {
        self.own = Own::Known;
        self.list_read();
    }
    pub fn device_fonts_read(&mut self) {
        self.device_known = true;
        self.list_read();
    }
    fn list_read(&self) { if self.own_fonts_known() && self.device_known { self.shop.fonts.all_known(); } }
    pub fn known_fonts(&self) -> Option<KnownFonts> { self.own_fonts_known().then(|| self.shop.fonts.known()) }

    pub fn file_arrived<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) {
        self.fetching = false;
        self.waiting.clear();
        self.due = (!self.demand.rows.is_empty()).then_some(now);
        session.fonts_arrived();
    }

    pub fn poll<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, now: u64) {
        if self.own == Own::Unread && session.uses_fonts() {
            self.own = Own::Reading;
            let (shop, owner) = (self.shop.clone(), self.owner.clone());
            self.files.request_async(|| false, move || async move { shop.read_own().await }, move |_| { owner.send(OwnerMsg::OwnFontsRead); });
            let (shop, owner) = (self.shop.clone(), self.owner.clone());
            self.lists.request_async(|| false, move || async move { shop.list_device(false).await }, move |_| { owner.send(OwnerMsg::DeviceFontsRead); });
        }
        if !self.fetching && let Some(file) = self.shop.fonts.next_file() {
            self.fetching = true;
            let (shop, fonts, place, owner) = (self.shop.clone(), self.shop.fonts.clone(), file.place.clone(), self.owner.clone());
            self.files.request_async(|| false, move || async move { shop.read(&place).await }, move |outcome| {
                fonts.arrived(file, match outcome { Outcome::Done(font) => font, Outcome::Cancelled | Outcome::Failed(_) => None });
                owner.send(OwnerMsg::FontFileArrived);
            });
        }
        if self.due.is_none_or(|due| due > now) || self.drawing { return; }
        self.due = None;
        self.draw(session, now);
    }

    fn show_ready_made(&mut self) -> bool {
        let ready_made: Vec<_> = self.demand.rows.iter().filter(|(preview, shown)| shown.is_none() && ready_made_picture(preview).is_some() && self.sent.insert((ctk::hash_key(preview), 0)))
            .map(|(preview, _)| preview.clone()).collect();
        if ready_made.is_empty() { return false; }
        self.drawing = true;
        let owner = self.owner.clone();
        self.pixels.request(|| false, move || decode_ready_made(ready_made), move |outcome| {
            let pictures = match outcome { Outcome::Done(pictures) => pictures, Outcome::Cancelled | Outcome::Failed(_) => Vec::new() };
            owner.send(OwnerMsg::FontPicturesReady { sample: 0, pictures, waits: None });
        });
        true
    }

    fn draw<R: CanvasRenderer>(&mut self, session: &UiSession<R>, now: u64) {
        if self.show_ready_made() { return; }
        let sample = self.demand.sample;
        let missing = self.demand.rows.iter().find(|(preview, shown)| *shown != Some(FontPictureShown::Own) && !self.waiting.contains(&ctk::hash_key(preview)) && !self.sent.contains(&(ctk::hash_key(preview), sample)));
        let Some((preview, _)) = missing.cloned() else { return };
        if self.settled > now || !session.filter_previews_idle() || !self.own_fonts_known() {
            self.due = Some(self.settled.max(now + SETTLED_NS / 4));
            return;
        }
        self.sent.insert((ctk::hash_key(&preview), sample));
        self.due = Some(now);
        let Some(story) = session.font_sample(&preview) else { return };
        self.drawing = true;
        let (fonts, width, owner) = (self.shop.fonts.clone(), self.demand.width as f32, self.owner.clone());
        self.pixels.request(|| false, move || draw_font_picture(&story, width, &fonts), move |outcome| {
            let (pictures, waits) = match outcome {
                Outcome::Done(FontPictureReply::Ready(picture)) => (vec![(preview, picture)], None),
                Outcome::Done(FontPictureReply::WaitsForFonts) => (Vec::new(), Some(ctk::hash_key(&preview))),
                Outcome::Done(FontPictureReply::Nothing) | Outcome::Cancelled | Outcome::Failed(_) => (Vec::new(), None),
            };
            owner.send(OwnerMsg::FontPicturesReady { sample, pictures, waits });
        });
    }

    pub fn drawn(&mut self, sample: u64, pictures: Vec<(FontPreview, FontPicture)>, waits: Option<u64>, now: u64) -> Vec<CompMsg> {
        self.drawing = false;
        self.due = Some(now);
        if let Some(id) = waits { self.sent.remove(&(id, sample)); self.waiting.insert(id); }
        if sample != 0 && sample != self.demand.sample { return Vec::new(); }
        pictures.into_iter().filter(|(preview, _)| self.demand.rows.iter().any(|(row, _)| row == preview)).map(|(preview, picture)| {
            let mut rgba: Vec<u8> = picture.alpha.iter().flat_map(|&alpha| [255, 255, 255, alpha]).collect();
            premultiply_rgba8(&mut rgba);
            CompMsg::UploadTexture { key: font_picture_key(&preview, sample, picture.extent), pool: font_picture_pool(), width: picture.extent[0], height: picture.extent[1], rgba }
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::platform::LoopWaker;
    use layer_ui::fonts::{FontGroup, FontPick};
    use std::time::Duration;

    struct NoopWaker;
    impl LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }

    #[test]
    fn every_row_shows_the_picture_packed_with_the_app_before_any_font_is_read() {
        let (owner, replies) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let fonts = Arc::new(LibraryFonts::new(layer_ui_kit::UI_FONT.fallbacks[0]));
        let shop = FontShop { fonts: fonts.clone(), store: None, device: None, worker: None, packaged: None };
        let mut work = FontWork::new(owner, crate::test_job_lane(), crate::test_job_lane(), crate::test_job_lane(), shop);
        let korean: Vec<FontPreview> = FontGroup::Korean.library_fonts().iter().map(|id| FontPick::plain(id.as_str()).seen_in(None)).collect();
        let rows = |shown| korean.iter().cloned().chain([FontPick::plain("device-komikneue").seen_in(None), FontPick::plain("oi").seen_in(Some(FontGroup::Arabic))]).map(|preview| (preview, shown)).collect();
        work.set_demand(FontPictureDemand { sample: 4, width: 300, rows: rows(None) }, 0);
        assert!(work.show_ready_made());
        let OwnerMsg::FontPicturesReady { sample, pictures, waits } = replies.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!("pictures") };
        assert!(pictures.iter().all(|(_, picture)| picture.alpha.iter().any(|alpha| *alpha > 128)));
        assert_eq!(work.drawn(sample, pictures, waits, 0).len(), korean.len());
        assert!(fonts.next_file().is_none() && !work.show_ready_made());
        work.set_demand(FontPictureDemand { sample: 5, width: 300, rows: rows(Some(FontPictureShown::ReadyMade)) }, 0);
        assert!(!work.show_ready_made(), "it stays until the font's own picture is there");
    }

    fn words_in(families: &[&str]) -> Vec<u8> {
        let texts: String = families.iter().enumerate()
            .map(|(line, family)| format!("<text x='10' y='{}' font-family='{family}' font-size='20'>Sea</text>", 30 + line * 30)).collect();
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='200' height='900'>{texts}</svg>").into_bytes()
    }

    fn import_words(shop: &FontShop, families: &[&str], mut before: impl FnMut(&LibraryFonts), mut after: impl FnMut(&LibraryFonts)) -> Result<(), layer_svg::SvgImportError> {
        let (words, limits) = (words_in(families), layer_svg::SvgImportLimits::from_app_limits(layer_core::ProjectLimits::for_import(), layer_ui::photo_decode_limits()));
        let import = shop.with_svg_fonts(|fonts| {
            before(fonts);
            let imported = layer_svg::import_svg_bytes_with_fonts(&words, "words.svg", &limits, &std::sync::atomic::AtomicBool::new(false), Some(fonts));
            after(fonts);
            imported
        });
        pollster::block_on(import).map(|imported| assert!(imported.report.items.is_empty(), "{:?}", imported.report.items))
    }

    fn shop_with_known_fonts() -> FontShop {
        let shop = FontShop::for_tests();
        shop.fonts.all_known();
        shop
    }

    #[test]
    fn an_import_waits_for_a_font_that_the_app_is_already_reading() {
        import_words(&shop_with_known_fonts(), &["Comic Neue"], |_| (), |fonts| { fonts.next_file(); }).unwrap();
    }

    #[test]
    fn an_import_goes_on_when_the_app_finishes_reading_its_font_first() {
        let shop = shop_with_known_fonts();
        import_words(&shop, &["Comic Neue"], |_| (), |fonts| if let Some(file) = fonts.next_file() {
            let font = pollster::block_on(shop.read(&file.place));
            fonts.arrived(file, font);
        }).unwrap();
    }

    #[test]
    fn an_import_reads_every_font_of_a_file_that_uses_many() {
        let families: Vec<&str> = [FontGroup::Comic, FontGroup::Handwriting, FontGroup::Titles].iter().flat_map(|group| group.library_fonts()).map(String::as_str).take(24).collect();
        assert_eq!(families.len(), 24);
        import_words(&shop_with_known_fonts(), &families, |_| (), |_| ()).unwrap();
    }

    #[test]
    fn an_import_whose_font_does_not_fit_in_memory_ends_with_a_sentence() {
        let large: Arc<[u8]> = [layer_ui_kit::UI_FONT.fallbacks[0], &vec![0; 65 << 20]].concat().into();
        let fill_memory = |fonts: &LibraryFonts| for _ in 0..2 { fonts.add(large.clone(), [7; 32]).unwrap(); };
        let error = import_words(&shop_with_known_fonts(), &["Comic Neue"], fill_memory, |_| ()).unwrap_err();
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        assert_eq!(layer_ui::localize_psd_error(layer_ui::encode_svg_import_error(&error), &english), "Too large for this device");
    }
}
