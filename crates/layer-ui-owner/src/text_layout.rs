use std::sync::Arc;

use ctk_runtime::{platform::JobLane, services::{ClipboardSource, DataPayload, PlatformServices}};
use layer_render::CanvasRenderer;
use layer_ui::{TextLayout, Typesetter, UiSession, font_files::LibraryFonts};

use crate::{owner::OwnerSender, owner_state::OwnerMsg};

pub(crate) struct TextWork {
    owner: OwnerSender,
    lane: JobLane,
    platform: Arc<dyn PlatformServices>,
    layout: Arc<dyn TextLayout>,
    running: bool,
}

impl TextWork {
    pub fn new(owner: OwnerSender, lane: JobLane, platform: Arc<dyn PlatformServices>, fonts: Arc<LibraryFonts>) -> Self {
        Self { owner, lane, platform, layout: Arc::new(Typesetter::new(fonts)), running: false }
    }

    pub fn finished(&mut self) { self.running = false; }

    pub fn poll<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>) {
        session.install_text_layout(&self.layout);
        if let Some(text) = session.take_copied_text() {
            self.platform.write_clipboard(ClipboardSource::Clipboard, DataPayload::text(text.to_string()), Box::new(|_| {}));
        }
        if !self.running && let Some(job) = session.take_text_layout() {
            let (owner, stopped) = (self.owner.clone(), job.stopped());
            self.running = self.lane.run(move || { owner.send(OwnerMsg::TextLaidOut(Box::new(job.run()))); });
            if !self.running && let Some(stopped) = stopped { self.owner.send(OwnerMsg::TextLaidOut(Box::new(stopped))); }
        }
    }
}
