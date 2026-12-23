use layer_canvas_host::frame_record::BENCH_FRAMES_HEADER;
use serde_json::{Value, json};

pub const RESULTS_SCHEMA: &str = "capy-brush-bench/2";
pub const SAMPLES_HEADER: &str = "run,repeat,gesture,contact,index,phase,time_ns,deadline_ns,sent_ns,x,y,pressure,altitude_deg,azimuth_deg\n";
pub const STREAMS: [&str; 3] = ["samples.csv", "events.jsonl", "frames.csv"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub samples: String,
    pub events: String,
    pub frames: String,
}

impl Output {
    pub fn started() -> Self {
        Self { samples: SAMPLES_HEADER.into(), frames: BENCH_FRAMES_HEADER.into(), ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty() && self.events.is_empty() && self.frames.is_empty()
    }

    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    pub fn streams(&self) -> [(&'static str, &str); 3] {
        [(STREAMS[0], &self.samples), (STREAMS[1], &self.events), (STREAMS[2], &self.frames)]
    }

    pub fn event(&mut self, t_ns: u64, run: Option<usize>, repeat: Option<u32>, kind: &str, detail: Value) {
        self.events.push_str(&json!({ "t_ns": t_ns, "run": run, "repeat": repeat, "kind": kind, "detail": detail }).to_string());
        self.events.push('\n');
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub run_id: String,
    pub build: Value,
    pub plan_sha256: String,
    pub runs: usize,
    pub frames: u64,
    pub samples: u64,
    pub valid: bool,
    pub refusal: Option<String>,
    pub error: Option<String>,
}

impl Summary {
    pub fn to_json(&self) -> String {
        json!({
            "run_id": self.run_id, "build": self.build, "plan_sha256": self.plan_sha256,
            "runs": self.runs, "frames": self.frames, "samples": self.samples, "valid": self.valid, "refusal": self.refusal,
            "error": self.error,
        }).to_string()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use dir::RunDir;

#[cfg(not(target_arch = "wasm32"))]
mod dir {
    use super::{Output, Summary, STREAMS};
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};

    #[derive(Debug)]
    pub struct RunDir {
        dir: PathBuf,
        first_error: Option<String>,
    }

    fn io(path: &Path, error: std::io::Error) -> String {
        format!("{}: {error}", path.display())
    }

    fn sync(path: &Path) -> Result<(), String> {
        OpenOptions::new().append(true).open(path).and_then(|file| file.sync_all()).map_err(|error| io(path, error))
    }

    impl RunDir {
        pub const DONE: &'static str = "done.json";

        pub fn create(dir: &Path) -> Result<Self, String> {
            fs::create_dir_all(dir).map_err(|error| io(dir, error))?;
            let done = dir.join(Self::DONE);
            if done.exists() {
                return Err(format!("{} already holds a finished run", dir.display()));
            }
            for name in STREAMS {
                let path = dir.join(name);
                File::create(&path).map_err(|error| io(&path, error))?;
            }
            Ok(Self { dir: dir.to_path_buf(), first_error: None })
        }

        pub fn append(&mut self, output: &Output) -> Result<(), String> {
            let written = output.streams().into_iter().filter(|(_, text)| !text.is_empty()).try_for_each(|(name, text)| {
                let path = self.dir.join(name);
                OpenOptions::new().append(true).open(&path).and_then(|mut file| file.write_all(text.as_bytes())).map_err(|error| io(&path, error))
            });
            if let Err(error) = &written {
                self.first_error.get_or_insert_with(|| error.clone());
            }
            written
        }

        pub fn replace(&self, name: &str, text: &str) -> Result<(), String> {
            let path = self.dir.join(name);
            let staged = self.dir.join(format!(".{name}.partial"));
            File::create(&staged)
                .and_then(|mut file| { file.write_all(text.as_bytes())?; file.sync_all() })
                .and_then(|()| fs::rename(&staged, &path))
                .map_err(|error| io(&path, error))
        }

        pub fn finish(mut self, output: &Output, meta: &str, mut summary: Summary) -> Result<PathBuf, String> {
            let streams = self.append(output).and_then(|()| STREAMS.iter().try_for_each(|name| sync(&self.dir.join(name))));
            let written = streams.and(self.replace("meta.json", meta));
            let failed = self.first_error.clone().or_else(|| written.err());
            if let Some(error) = &failed {
                (summary.valid, summary.error) = (false, Some(error.clone()));
            }
            self.replace(Self::DONE, &summary.to_json())?;
            failed.map_or(Ok(self.dir), Err)
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("capy-bench-results-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn done_json_appears_only_after_every_other_file_is_complete() {
        let dir = scratch("atomic");
        let mut run = RunDir::create(&dir).unwrap();
        run.replace("meta.json", "{\"partial\":true}").unwrap();
        let mut output = Output::started();
        output.samples.push_str("0,0,block-in,0,0,down,1,1,1,10,10,0.5,60,135\n");
        output.event(5, Some(0), Some(0), "run_begin", Value::Null);
        run.append(&output.take()).unwrap();
        assert!(!dir.join(RunDir::DONE).exists());
        output.frames.push_str("frame rows\n");
        let summary = Summary { run_id: "p-1".into(), build: json!({"commit": "abc"}), plan_sha256: "00".into(), runs: 1, frames: 1, samples: 1, valid: true, refusal: None, error: None };
        let finished = run.finish(&output, "{\"complete\":true}", summary).unwrap();
        assert_eq!(finished, dir);
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("samples.csv"), format!("{SAMPLES_HEADER}0,0,block-in,0,0,down,1,1,1,10,10,0.5,60,135\n"));
        assert_eq!(read("frames.csv"), format!("{BENCH_FRAMES_HEADER}frame rows\n"));
        assert_eq!(read("meta.json"), "{\"complete\":true}");
        let events: Value = serde_json::from_str(read("events.jsonl").trim()).unwrap();
        assert_eq!((events["kind"].as_str(), events["run"].as_u64()), (Some("run_begin"), Some(0)));
        let done: Value = serde_json::from_str(&read(RunDir::DONE)).unwrap();
        assert_eq!(done, json!({"run_id": "p-1", "build": {"commit": "abc"}, "plan_sha256": "00", "runs": 1, "frames": 1, "samples": 1, "valid": true, "refusal": null, "error": null}));
        let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().into_string().unwrap()).filter(|n| n.starts_with('.')).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        assert!(RunDir::create(&dir).unwrap_err().contains("already holds a finished run"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn finishing_syncs_each_stream_through_a_writable_handle_and_a_failure_still_writes_an_invalid_done_json() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("sync");
        let run = RunDir::create(&dir).unwrap();
        let samples = dir.join("samples.csv");
        std::fs::set_permissions(&samples, std::fs::Permissions::from_mode(0o444)).unwrap();
        if std::fs::OpenOptions::new().append(true).open(&samples).is_ok() {
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
        let summary = Summary { run_id: "p-1".into(), build: Value::Null, plan_sha256: "00".into(), runs: 1, frames: 0, samples: 0, valid: true, refusal: None, error: None };
        let error = run.finish(&Output::default(), "{\"complete\":true}", summary).unwrap_err();
        assert!(error.contains("samples.csv"), "{error}");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("meta.json"), "{\"complete\":true}");
        let done: Value = serde_json::from_str(&read(RunDir::DONE)).unwrap();
        assert_eq!((done["valid"].as_bool(), done["error"].as_str()), (Some(false), Some(error.as_str())));
        std::fs::set_permissions(&samples, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_earlier_failed_append_makes_the_finished_receipt_invalid_and_names_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("append");
        let mut run = RunDir::create(&dir).unwrap();
        let samples = dir.join("samples.csv");
        std::fs::set_permissions(&samples, std::fs::Permissions::from_mode(0o444)).unwrap();
        let mut output = Output::default();
        output.samples.push_str("row\n");
        let refused = run.append(&output);
        std::fs::set_permissions(&samples, std::fs::Permissions::from_mode(0o644)).unwrap();
        let Err(first) = refused else {
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        };
        let summary = Summary { run_id: "p-1".into(), build: Value::Null, plan_sha256: "00".into(), runs: 1, frames: 0, samples: 1, valid: true, refusal: None, error: None };
        assert_eq!(run.finish(&Output::default(), "{}", summary), Err(first.clone()));
        let done: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(RunDir::DONE)).unwrap()).unwrap();
        assert_eq!((done["valid"].as_bool(), done["error"].as_str()), (Some(false), Some(first.as_str())));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
