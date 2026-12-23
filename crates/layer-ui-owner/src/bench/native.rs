use super::{BenchHost, BenchRunner, DocumentKind, Output, PhotoSource, RESULTS_SCHEMA, RunDir, Summary, build_info, build_profile, measurable, parse_plan};
use crate::app::{BenchArgs, GpuApp};
use crate::owner::OwnerSender;
use crate::owner_state::OwnerMsg;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const SPIN_NS: u64 = 300_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultsDir {
    Exact(PathBuf),
    Under(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanFile {
    Exact(PathBuf),
    Under { root: PathBuf, relative: PathBuf },
}

impl PlanFile {
    fn path(&self) -> PathBuf {
        match self {
            Self::Exact(path) => path.clone(),
            Self::Under { root, relative } => root.join(relative),
        }
    }

    pub(super) fn resolve(&self) -> Result<PathBuf, String> {
        let Self::Under { root, relative } = self else { return Ok(self.path()) };
        let refused = || format!("the bench plan {} is not a file under {}", relative.display(), root.display());
        let root = root.canonicalize().map_err(|_| refused())?;
        let plan = root.join(relative).canonicalize().map_err(|_| refused())?;
        (relative.is_relative() && plan.starts_with(&root) && plan.is_file()).then_some(plan).ok_or_else(refused)
    }
}

#[derive(Clone, Debug)]
pub struct BenchLaunch {
    pub plan: PlanFile,
    pub results: ResultsDir,
    pub close_when_done: bool,
    pub replay: ReplayThread,
}

#[derive(Clone, Copy, Debug)]
pub struct ReplayThread {
    pub raise: fn() -> Result<String, String>,
    pub wait: &'static str,
    pub wait_until: fn(&dyn Fn() -> u64, u64),
}

impl ReplayThread {
    pub fn sleeping(raise: fn() -> Result<String, String>) -> Self {
        Self { raise, wait: "sleep", wait_until: sleep_until }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BenchOutcome(Arc<OnceLock<bool>>);

impl BenchOutcome {
    pub fn exit_code(&self) -> i32 {
        match self.0.get() {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        }
    }
}

impl BenchLaunch {
    pub fn desktop(args: BenchArgs, raise_thread: fn() -> Result<String, String>) -> Self {
        Self { plan: PlanFile::Exact(args.plan), results: ResultsDir::Exact(args.out), close_when_done: true, replay: ReplayThread::sleeping(raise_thread) }
    }
}

pub fn refuse_forwarded(args: &BenchArgs, host: &BenchHost) -> ! {
    let detail = json!({ "plan": args.plan, "reason": "another instance of this bench build is already running" });
    let unused = args.out.read_dir().map_or(true, |mut entries| entries.next().is_none());
    if unused && let Err(error) = refuse(&args.out, host, &PlanEcho::default(), "forwarded_launch", detail) {
        eprintln!("{error}");
    }
    eprintln!("Another bench instance is running; this launch was not run.");
    std::process::exit(3);
}

pub fn start(app: &GpuApp, launch: BenchLaunch, host: BenchHost) -> BenchOutcome {
    let outcome = BenchOutcome::default();
    let (owner, shared, finished) = (app.owner.clone(), Arc::clone(&app.shared), outcome.clone());
    let spawned = std::thread::Builder::new().name("capy-bench".into()).spawn(move || {
        run_then_close(&owner, &|| shared.now_ns(), &launch, &host, &finished);
    });
    if let Err(error) = spawned {
        eprintln!("Cannot start the bench runner: {error}");
    }
    outcome
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanEcho {
    pub run_id: String,
    pub sha256: String,
}

pub fn refuse(dir: &Path, host: &BenchHost, plan: &PlanEcho, kind: &str, detail: Value) -> Result<PathBuf, String> {
    let run_dir = RunDir::create(dir)?;
    let mut output = Output::started();
    output.event(0, None, None, kind, detail);
    let meta = json!({ "schema": RESULTS_SCHEMA, "run_id": plan.run_id, "complete": true, "build": build_info(host), "refusal": kind, "runs": [] });
    let summary = Summary {
        run_id: plan.run_id.clone(), build: build_info(host), plan_sha256: plan.sha256.clone(), runs: 0, frames: 0, samples: 0, valid: false,
        refusal: Some(kind.into()), error: None,
    };
    run_dir.finish(&output, &meta.to_string(), summary)
}

pub(super) fn run_then_close(owner: &OwnerSender, clock: &dyn Fn() -> u64, launch: &BenchLaunch, host: &BenchHost, outcome: &BenchOutcome) {
    let _ = outcome.0.set(run(owner, clock, launch, host));
    if launch.close_when_done {
        owner.send(OwnerMsg::BenchQuit);
    }
}

fn run(owner: &OwnerSender, clock: &dyn Fn() -> u64, launch: &BenchLaunch, host: &BenchHost) -> bool {
    match prepare(launch, host, build_profile()) {
        Ok((runner, dir)) => drive(owner, clock, launch.replay.wait_until, runner, dir),
        Err((dir, kind, error, echo)) => {
            eprintln!("Bench plan {} refused: {error}", launch.plan.path().display());
            if let Err(write) = refuse(&dir, host, &echo, kind, json!(error)) {
                eprintln!("{write}");
            }
            false
        }
    }
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis())
}

type Refusal = (PathBuf, &'static str, String, PlanEcho);

pub(super) fn prepare(launch: &BenchLaunch, host: &BenchHost, profile: &str) -> Result<(BenchRunner, RunDir), Refusal> {
    let refused_dir = || match &launch.results {
        ResultsDir::Exact(dir) => dir.clone(),
        ResultsDir::Under(root) => root.join(format!("refused-{}", unix_ms())),
    };
    let unread = PlanEcho::default();
    measurable(profile).map_err(|error| (refused_dir(), "debug_build", error, unread.clone()))?;
    let replay_thread = match (launch.replay.raise)() {
        Ok(priority) => json!({ "priority": priority, "wait": launch.replay.wait }),
        Err(refused) => json!({ "refused": refused, "wait": launch.replay.wait }),
    };
    let plan_path = launch.plan.resolve().map_err(|error| (refused_dir(), "plan_refused", error, unread.clone()))?;
    let text = std::fs::read_to_string(&plan_path).map_err(|error| (refused_dir(), "plan_refused", format!("{}: {error}", plan_path.display()), unread.clone()))?;
    let read = PlanEcho { run_id: String::new(), sha256: layer_ui::paper_library::sha256_hex(text.as_bytes()) };
    let plan = parse_plan(&text).map_err(|error| (refused_dir(), "plan_refused", error, read))?;
    let run_id = plan.run_id.clone().unwrap_or_else(|| format!("{}-{}", plan.name, unix_ms()));
    let echo = PlanEcho { run_id: run_id.clone(), sha256: plan.sha256.clone() };
    let dir = match &launch.results {
        ResultsDir::Exact(dir) => dir.clone(),
        ResultsDir::Under(root) => root.join(&run_id),
    };
    let photo = match (plan.document.kind, plan.document.path.as_deref()) {
        (DocumentKind::Blank, _) | (_, None) => None,
        (_, Some(path)) => {
            let path = plan_path.parent().unwrap_or(Path::new(".")).join(path);
            if !path.is_file() {
                return Err((dir, "plan_refused", format!("the fixture {} is missing", path.display()), echo));
            }
            Some(PhotoSource::Path(path))
        }
    };
    let run_dir = RunDir::create(&dir).map_err(|error| (dir.clone(), "plan_refused", error, echo.clone()))?;
    let mut runner = BenchRunner::new(plan, photo, host.clone(), run_id);
    runner.replay_thread = replay_thread;
    run_dir.replace("meta.json", &runner.meta(false)).map_err(|error| (dir.clone(), "plan_refused", error, echo))?;
    Ok((runner, run_dir))
}

pub(super) fn drive(owner: &OwnerSender, clock: &dyn Fn() -> u64, wait_until: fn(&dyn Fn() -> u64, u64), mut runner: BenchRunner, mut dir: RunDir) -> bool {
    loop {
        let step = runner.poll(clock());
        for msg in step.send {
            let enqueued = clock();
            owner.send(msg);
            runner.sent(enqueued);
        }
        if let Some(finished) = runner.finished() {
            let (meta, done, valid) = (finished.meta.clone(), finished.done.clone(), finished.valid);
            let output = runner.take_output();
            return match dir.finish(&output, &meta, done) {
                Ok(path) => {
                    eprintln!("Bench results: {}", path.display());
                    valid
                }
                Err(error) => {
                    eprintln!("Cannot finish the bench results: {error}");
                    false
                }
            };
        }
        if !runner.in_gesture() {
            let output = runner.take_output();
            if !output.is_empty() && let Err(error) = dir.append(&output) {
                eprintln!("Cannot write bench results: {error}");
            }
        }
        wait_until(clock, step.wake_at_ns);
    }
}

pub(super) fn sleep_until(clock: &dyn Fn() -> u64, wake_at_ns: u64) {
    loop {
        let now = clock();
        if now >= wake_at_ns {
            return;
        }
        let left = wake_at_ns - now;
        if left > SPIN_NS {
            std::thread::sleep(Duration::from_nanos(left - SPIN_NS));
        } else {
            std::thread::yield_now();
        }
    }
}
