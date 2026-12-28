use crate::{owner::OwnerSender, owner_state::OwnerMsg};
use ctk::style::text_measure::ResidentFontStore;
use ctk_runtime::platform::{JobLane, LoopWaker, Outcome};
use layer_core::{brush_pictures::BrushPictures, tip_masks::picture_file};
use layer_host::PackagedFiles;
use layer_ui::font_files::EAST_ASIAN_FONT_FILE;
use std::sync::Arc;

pub(crate) const PICTURES_AT_ONCE: usize = 6;
const EAST_ASIAN_LANGUAGES: &[&str] = &["ja", "ko", "zh"];

pub(crate) struct LateFiles {
    files: PackagedFiles,
    owner: OwnerSender,
    pictures: &'static BrushPictures,
    interface: Arc<ResidentFontStore>,
    idle: Vec<JobLane>,
    font_lane: Option<JobLane>,
    brush: Option<u32>,
    rest_started: bool,
}

impl LateFiles {
    pub fn new(files: PackagedFiles, owner: OwnerSender, waker: Arc<dyn LoopWaker>, pictures: &'static BrushPictures, interface: Arc<ResidentFontStore>, idle: Vec<JobLane>, font_lane: JobLane) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.wake());
        pictures.wake_fetcher(wake.clone());
        interface.expect_font(EAST_ASIAN_LANGUAGES, wake);
        Self { files, owner, pictures, interface, idle, font_lane: Some(font_lane), brush: None, rest_started: false }
    }

    pub fn picture_arrived(&mut self, lane: JobLane) { self.idle.push(lane); }

    pub fn font_arrived(&mut self, lane: JobLane, font: Option<Arc<[u8]>>) {
        self.font_lane = Some(lane);
        if let Some(font) = font { self.interface.expected_font_arrived(font, '一'); }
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
        if self.interface.asked_for_font() && let Some(lane) = self.font_lane.take() {
            let (files, owner, used) = (self.files.clone(), self.owner.clone(), lane.clone());
            lane.request_async(|| false, move || async move { files.read_late(EAST_ASIAN_FONT_FILE).await }, move |outcome| {
                owner.send(OwnerMsg::LateFontRead(used, if let Outcome::Done(font) = outcome { font } else { None }));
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
    use layer_core::tip_masks::{BRIGHTLING_STROKE_TEXTURE, SLAB_TIP_ASSET, builtin_picture_png};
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
            OwnerMsg::LateFontRead(lane, font) => late.font_arrived(lane, font),
            _ => panic!("an answer about a late file"),
        }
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
        let mut late = LateFiles::new(PackagedFiles::from_source(line.clone()), owner, Arc::new(NoopWaker), pictures, interface.clone(), vec![crate::test_job_lane()], crate::test_job_lane());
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
}
