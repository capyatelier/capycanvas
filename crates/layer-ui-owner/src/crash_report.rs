use crate::{OwnerMsg, OwnerSender, file_delivery::{FileDelivery, choose_and_save}};
use ctk_runtime::platform::JobLane;
use ctk_runtime::services::{FileChooserMode, FileChooserRequest, FileFilter, PlatformServices};
use layer_host::crash_report::{System, compose};
use layer_ui::{Localizer, MessageId, snapshot::CrashReportButton};
use std::sync::Arc;

pub(crate) struct CrashReportWork {
    owner: OwnerSender,
    platform: Arc<dyn PlatformServices>,
    files: JobLane,
    facts: Option<fn() -> System>,
    saving: bool,
}

impl CrashReportWork {
    pub fn new(owner: OwnerSender, platform: Arc<dyn PlatformServices>, files: JobLane, facts: Option<fn() -> System>) -> Self {
        Self { owner, platform, files, facts, saving: false }
    }

    pub fn view(&self) -> CrashReportButton {
        match self.facts {
            None => CrashReportButton::Unavailable,
            Some(_) if self.saving => CrashReportButton::Saving,
            Some(_) => CrashReportButton::Ready,
        }
    }

    pub fn click(&mut self, details: String, now_ms: u64, loc: &Localizer) {
        let Some(facts) = self.facts.filter(|_| !self.saving) else { return; };
        self.saving = true;
        let chooser = FileChooserRequest {
            mode: FileChooserMode::Save { name: "capy-canvas-crash-report.txt".into() },
            title: loc.text(MessageId::DIAGNOSTICS_SAVE_CRASH_REPORT),
            accept_label: loc.text(MessageId::COMMON_SAVE),
            filters: vec![FileFilter { name: loc.text(MessageId::DIAGNOSTICS_CRASH_REPORT_FILE_TYPE), extensions: vec!["txt"] }],
            folder: None,
        };
        choose_and_save(&self.platform, &self.files, &self.owner, chooser,
            move || Ok(compose(&details, &facts(), layer_core::run_log::running(), now_ms).into_bytes()), OwnerMsg::CrashReportDelivered);
    }

    pub fn delivered(&mut self, result: Result<FileDelivery, String>) -> Result<(), String> {
        self.saving = false;
        result.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::services::*;
    use std::{sync::mpsc, time::Duration};

    struct Chooser(mpsc::Sender<Completion<FileChoice>>);
    impl PlatformServices for Chooser {
        fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
            assert_eq!((&*request.title, &request.mode), ("Save crash report", &FileChooserMode::Save { name: "capy-canvas-crash-report.txt".into() }));
            self.0.send(done).unwrap();
            Pending::done()
        }
        fn clipboard_kinds(&self, _: ClipboardSource) -> DataKinds { unreachable!() }
        fn read_clipboard(&self, _: ClipboardSource, _: DataKinds, _: Completion<Option<DataPayload>>) -> Pending { unreachable!() }
        fn write_clipboard(&self, _: ClipboardSource, _: DataPayload, _: Completion<()>) { unreachable!() }
        fn system_settings(&self) -> &SystemSettingsSource { unreachable!() }
    }
    struct Waker;
    impl ctk_runtime::platform::LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

    #[test]
    fn the_button_writes_a_report_the_painter_can_read_and_works_again_after_a_cancel_or_a_failure() {
        let (owner, messages) = crate::owner_channel(Arc::new(Waker));
        let (requests, opened) = mpsc::channel();
        let facts = || System { facts: vec![("Windows build", "19045.5011".into())], events: Vec::new() };
        let mut button = CrashReportWork::new(owner, Arc::new(Chooser(requests)), crate::test_job_lane(), Some(facts));
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let folder = std::env::temp_dir().join(format!("capy-crash-report-{}", layer_core::PortableId::random()));
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("report.txt");
        let wait = Duration::from_secs(5);
        for (choice, saved) in [(None, true), (Some(folder.clone()), false), (Some(file.clone()), true)] {
            assert_eq!(button.view(), CrashReportButton::Ready);
            button.click("Version: 1.2.0".into(), 0, &loc);
            button.click("Version: 1.2.0".into(), 0, &loc);
            assert_eq!(button.view(), CrashReportButton::Saving);
            let chosen = opened.recv_timeout(wait).unwrap();
            assert!(opened.try_recv().is_err(), "a second click opened a second dialog");
            chosen(Ok(choice.map_or(FileChoice::Cancelled, |path| FileChoice::Selected(vec![FileHandle::local(path)]))));
            let OwnerMsg::CrashReportDelivered(result) = messages.recv_timeout(wait).unwrap() else { panic!("unexpected owner event") };
            assert_eq!(button.delivered(result).is_ok(), saved);
        }
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        for line in ["Version: 1.2.0", "Windows build: 19045.5011", "Nothing about a crash."] { assert!(text.lines().any(|found| found == line), "{text}"); }
    }
}
