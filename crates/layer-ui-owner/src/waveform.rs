use ctk_runtime::platform::JobLane;
use crate::{
    capy_app::{waveform_key, waveform_pool},
    owner::OwnerSender, owner_state::OwnerMsg,
};
use ctk_runtime::state::CompMsg;
use layer_ui::snapshot::WaveformRequest;

pub(crate) struct WaveformUpload {
    owner: OwnerSender,
    desired: Option<u64>,
    queued: Option<WaveformRequest>,
    running: bool,
    ready: Option<CompMsg>,
}

impl WaveformUpload {
    pub fn new(owner: OwnerSender) -> Self {
        Self { owner, desired: None, queued: None, running: false, ready: None }
    }

    pub fn set(&mut self, request: Option<WaveformRequest>) {
        let revision = request.as_ref().map(|source| source.revision);
        if self.desired != revision {
            self.desired = revision;
            self.queued = request;
            self.ready = None;
        }
    }

    pub fn prepared(&mut self, revision: u64, pixels: Option<([u32; 2], Vec<u8>)>) {
        self.running = false;
        if self.desired == Some(revision) {
            self.queued = None;
            self.ready = pixels.map(|([width, height], rgba)| CompMsg::UploadTexture {
                key: waveform_key(width, height, revision), pool: waveform_pool(), width, height, rgba,
            });
        }
    }

    pub fn poll(&mut self, idle: bool, worker: &JobLane) -> Option<CompMsg> {
        if !idle { return None; }
        if !self.running && let Some(source) = self.queued.take() {
            let owner = self.owner.clone();
            self.running = worker.run(move || {
                owner.send(OwnerMsg::WaveformPrepared { revision: source.revision, pixels: source.pixels() });
            });
        }
        self.ready.take()
    }
}
