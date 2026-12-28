use crate::{fonts::FontShop, owner::OwnerSender, owner_state::OwnerMsg};
use ctk::style::text_measure::{Blob, FallbackQuery, FontPackage, GenericFamily, ResidentFontStore};
use ctk_runtime::platform::{JobLane, LoopWaker, Outcome};
use layer_core::{brush_pictures::BrushPictures, tip_masks::picture_file};
use layer_host::PackagedFiles;
use layer_ui::font_files::{EAST_ASIAN_FONT_FILE, InterfaceFont, interface_font};
use std::sync::Arc;

pub(crate) const PICTURES_AT_ONCE: usize = 6;
const EAST_ASIAN_LANGUAGES: &[&str] = &["ja", "ko", "zh"];

pub(crate) struct LateFiles {
    files: PackagedFiles,
    owner: OwnerSender,
    pictures: &'static BrushPictures,
    interface: Arc<ResidentFontStore>,
    shop: FontShop,
    idle: Vec<JobLane>,
    font_lane: Option<JobLane>,
    brush: Option<u32>,
    rest_started: bool,
}

impl LateFiles {
    pub fn new(shop: FontShop, owner: OwnerSender, waker: Arc<dyn LoopWaker>, pictures: &'static BrushPictures, interface: Arc<ResidentFontStore>, idle: Vec<JobLane>, font_lane: JobLane) -> Option<Self> {
        let files = shop.packaged.clone()?;
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.wake());
        pictures.wake_fetcher(wake.clone());
        interface.find_fonts(EAST_ASIAN_LANGUAGES, '一', wake);
        Some(Self { files, owner, pictures, interface, shop, idle, font_lane: Some(font_lane), brush: None, rest_started: false })
    }

    pub fn picture_arrived(&mut self, lane: JobLane) { self.idle.push(lane); }

    pub fn font_arrived(&mut self, lane: JobLane, font: InterfaceFont, bytes: Option<Arc<[u8]>>) {
        self.font_lane = Some(lane);
        let comes_from_it = |letter: &FallbackQuery| interface_font(letter.ch, letter.is_emoji).as_ref() == Some(&font);
        let Some(bytes) = bytes else { return self.interface.letters_delayed(comes_from_it) };
        let blobs = vec![Blob::new(Arc::new(bytes))];
        let package = if font.is_color { FontPackage::generic(GenericFamily::Emoji, blobs) } else { FontPackage::fallback(blobs) };
        self.interface.letters_settled(comes_from_it, Some(package));
    }

    pub fn poll(&mut self, brush: u32, brush_declared: bool, by_need: impl FnOnce() -> Vec<&'static str>) {
        if self.brush.replace(brush) != Some(brush) { self.files.retry_now(); }
        while !self.idle.is_empty() && let Some(asset) = self.pictures.next() {
            let lane = self.idle.pop().unwrap();
            let (files, pictures, owner, used) = (self.files.clone(), self.pictures, self.owner.clone(), lane.clone());
            lane.request_async(|| false, move || async move { files.read_late(&picture_file(asset)?).await }, move |outcome| {
                pictures.arrived(asset, if let Outcome::Done(png) = outcome { png } else { None });
                owner.send(OwnerMsg::LatePictureRead(used));
            });
        }
        while self.font_lane.is_some() && let Some(letter) = self.interface.wanted_letter() {
            let Some(font) = interface_font(letter.ch, letter.is_emoji) else {
                self.interface.letters_settled(|other| *other == letter, None);
                continue;
            };
            let lane = self.font_lane.take().unwrap();
            let (shop, file, owner, used) = (self.shop.clone(), font.file.clone(), self.owner.clone(), lane.clone());
            lane.request_async(|| false, move || async move { shop.read_late(&file).await }, move |outcome| {
                owner.send(OwnerMsg::LateFontRead(used, font, if let Outcome::Done(bytes) = outcome { bytes } else { None }));
            });
        }
        if !self.rest_started && brush_declared && !self.pictures.waits() && !self.interface.locale_awaits_font() {
            self.rest_started = true;
            let pictures = by_need().into_iter().filter(|asset| self.pictures.comes_later(asset));
            self.files.start_background(pictures.filter_map(picture_file).chain([EAST_ASIAN_FONT_FILE.into()]).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::style::text_measure::ParleyTextMeasurer;
    use ctk_runtime::platform::{LoopHost, ThreadLoopHost};
    use ctk_scene::TextMeasurer;
    use layer_core::tip_masks::{BRIGHTLING_STROKE_TEXTURE, SLAB_TIP_ASSET, builtin_picture_png};
    use layer_ui::font_files::LibraryFonts;
    use layer_host::packaged_files::{PACKAGED_MANIFEST_NAME, PackagedFileError, PackagedSource};
    use std::{sync::{Mutex, mpsc::Receiver}, time::Duration};

    struct NoopWaker;
    impl LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }

    struct Line { files: Vec<(String, Vec<u8>)>, broken: Mutex<Vec<String>>, read: Mutex<Vec<String>> }
    impl PackagedSource for Line {
        fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError> {
            let files: serde_json::Map<_, _> = self.files.iter().map(|(name, bytes)| (name.clone(),
                serde_json::json!({ "path": name, "size": bytes.len(), "sha256": layer_ui::paper_library::sha256_hex(bytes) }))).collect();
            Ok(serde_json::json!({ "schema": 1, "files": files, "name": PACKAGED_MANIFEST_NAME }).to_string().into_bytes())
        }
        fn read_path(&self, path: &str, _: u64) -> Result<Vec<u8>, PackagedFileError> {
            self.read.lock().unwrap().push(path.into());
            let mut broken = self.broken.lock().unwrap();
            if let Some(at) = broken.iter().position(|name| name == path) { broken.remove(at); return Err(PackagedFileError::Unavailable); }
            Ok(self.files.iter().find(|(name, _)| name == path).unwrap().1.clone())
        }
    }

    fn answer(late: &mut LateFiles, replies: &Receiver<OwnerMsg>) {
        match replies.recv_timeout(Duration::from_secs(10)).unwrap() {
            OwnerMsg::LatePictureRead(lane) => late.picture_arrived(lane),
            OwnerMsg::LateFontRead(lane, font, bytes) => late.font_arrived(lane, font, bytes),
            _ => panic!("an answer about a late file"),
        }
    }

    fn shop(line: &Arc<Line>) -> FontShop {
        let worker = ThreadLoopHost::default().worker_lane("capy-fonts").ok();
        FontShop { fonts: Arc::new(LibraryFonts::with_packaged_menu_font()), store: None, device: None, worker, packaged: Some(PackagedFiles::from_source(line.clone())) }
    }

    #[test]
    fn a_wanted_picture_is_read_before_the_rest_and_comes_after_a_broken_download() {
        let png = |asset| builtin_picture_png(asset).unwrap().into_owned();
        let [slab, brightling] = [SLAB_TIP_ASSET, BRIGHTLING_STROKE_TEXTURE].map(|asset| picture_file(asset).unwrap());
        let line = Arc::new(Line {
            files: vec![(slab.clone(), png(SLAB_TIP_ASSET)), (brightling.clone(), png(BRIGHTLING_STROKE_TEXTURE)), (EAST_ASIAN_FONT_FILE.into(), vec![1; 8])],
            broken: Mutex::new(vec![slab.clone()]), read: Mutex::default(),
        });
        let pictures: &'static BrushPictures = Box::leak(Box::new(BrushPictures::new(|_| true)));
        let interface = ResidentFontStore::from_packages(Vec::new());
        let (owner, replies) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let mut late = LateFiles::new(shop(&line), owner, Arc::new(NoopWaker), pictures, interface.clone(), vec![crate::test_job_lane()], crate::test_job_lane()).unwrap();
        let (first, second) = (pictures.want(BRIGHTLING_STROKE_TEXTURE), pictures.want(SLAB_TIP_ASSET));
        let nothing_yet = || -> Vec<&'static str> { panic!("the rest waits for the brush in use") };
        for _ in 0..3 {
            late.poll(1, true, nothing_yet);
            answer(&mut late, &replies);
        }
        assert_eq!(*line.read.lock().unwrap(), [slab.clone(), slab, brightling]);
        assert_eq!(second.get().unwrap()[..], png(SLAB_TIP_ASSET));
        assert_eq!(first.get().unwrap()[..], png(BRIGHTLING_STROKE_TEXTURE));

        interface.set_locale("ja");
        assert!(interface.locale_awaits_font());
        late.poll(1, true, nothing_yet);
        answer(&mut late, &replies);
        assert!(!interface.awaits_font());
        let mut rest = false;
        late.poll(1, false, nothing_yet);
        late.poll(1, true, || { rest = true; Vec::new() });
        assert!(rest);
        late.poll(1, true, nothing_yet);
    }

    #[test]
    fn a_name_in_letters_the_interface_font_lacks_gets_them_from_the_library() {
        let [emoji, hindi] = [('😀', true), ('न', false)].map(|(letter, is_emoji)| interface_font(letter, is_emoji).unwrap().file);
        let line = Arc::new(Line {
            files: [&emoji, &hindi].map(|name| (name.clone(), crate::fonts::checked_in(name).unwrap())).into(),
            broken: Mutex::new(vec![emoji.clone()]), read: Mutex::default(),
        });
        let interface = ResidentFontStore::from_packages(Vec::new());
        layer_ui_kit::UI_FONT.install_as_sans(&interface);
        let (owner, replies) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let pictures = Box::leak(Box::new(BrushPictures::new(|_| true)));
        let mut late = LateFiles::new(shop(&line), owner, Arc::new(NoopWaker), pictures, interface.clone(), Vec::new(), crate::test_job_lane()).unwrap();
        let boxes = |name: &str| {
            let mut measurer = ParleyTextMeasurer::with_fonts(interface.clone());
            measurer.measure(name, 13., 400., None);
            measurer.has_unresolved()
        };
        assert!(boxes("Sky 😀🎨 नभ"));
        while interface.awaits_font() {
            late.poll(1, false, Vec::new);
            answer(&mut late, &replies);
        }
        assert!(!boxes("Sky 😀🎨 नभ"));
        assert_eq!(*line.read.lock().unwrap(), [emoji.clone(), hindi, emoji]);
        assert!(boxes("ক") && interface.awaits_font());
        late.poll(1, false, Vec::new);
        assert!(!interface.awaits_font(), "a letter no font has shows its box");
    }
}
