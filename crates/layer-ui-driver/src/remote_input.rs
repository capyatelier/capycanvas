use crate::protocol::{DriverInput, InputDriver};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct RemoteInput {
    pub dir: PathBuf,
    pub step: usize,
    settle_ms: u64,
    timeout: Duration,
}

impl RemoteInput {
    pub fn new() -> Self {
        Self::with_dir(
            std::env::var_os("LAYER_NATIVE_INPUT_DIR")
                .expect("LAYER_NATIVE_INPUT_DIR")
                .into(),
        )
    }

    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            step: 0,
            settle_ms: 100,
            timeout: Duration::from_secs(30),
        }
    }

    pub fn settle_ms(mut self, settle_ms: u64) -> Self {
        self.settle_ms = settle_ms;
        self
    }

    pub fn timeout_secs(mut self, seconds: u64) -> Self {
        self.timeout = Duration::from_secs(seconds);
        self
    }

    pub fn ready(&self) {
        std::fs::write(self.dir.join("ready"), "ready").unwrap();
    }

    pub fn perform(&mut self, events: serde_json::Value) -> usize {
        let step_index = self.step;
        let file = self.dir.join(format!("step-{step_index}.json"));
        let temporary = file.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec(&events).unwrap()).unwrap();
        std::fs::rename(temporary, file).unwrap();
        let deadline = Instant::now() + self.timeout;
        let done_path = self.dir.join(format!("done-{step_index}"));
        while !done_path.exists() {
            assert!(Instant::now() < deadline, "native input step {step_index} timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.step += 1;
        if self.settle_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.settle_ms));
        }
        step_index
    }

    pub fn trace_timestamps_ns(&self, step_index: usize) -> Vec<u64> {
        std::fs::read(self.dir.join(format!("trace-{step_index}.json")))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<serde_json::Value>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row["event"].get("wait_ms").is_none())
            .filter_map(|row| row["ns"].as_u64())
            .collect()
    }

    pub fn finish(&self) {
        std::fs::write(self.dir.join("finished"), "done").unwrap();
    }
}

impl Default for RemoteInput {
    fn default() -> Self {
        Self::new()
    }
}

impl InputDriver for RemoteInput {
    fn ready(&self) {
        RemoteInput::ready(self);
    }

    fn perform(&mut self, events: &[DriverInput]) -> Vec<u64> {
        let payload = serde_json::Value::Array(
            events.iter().map(DriverInput::to_remote_json).collect(),
        );
        let step_index = RemoteInput::perform(self, payload);
        self.trace_timestamps_ns(step_index)
    }

    fn finish(&self) {
        RemoteInput::finish(self);
    }
}
