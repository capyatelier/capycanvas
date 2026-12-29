use std::{
    fmt,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}},
    thread::Thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LINE: usize = 160;
const LINES: u64 = 400;
const SHADER_LINES: u64 = 160;
const STEP_LINES: u64 = LINES - SHADER_LINES;
const KEPT_FROM_START: u64 = 4;
const STOPPED_RUNS: usize = 3;
const PACE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Canvas {
    pub zoom: f32,
    pub drawing: [u32; 2],
    pub window: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardMemory {
    pub used: u64,
    pub offered: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum Note<'a> {
    Opened { version: &'a str },
    Card { name: &'a str, api: &'a str, driver: &'a str },
    Surface { present: &'a str, format: &'a str },
    Canvas(Canvas, Option<CardMemory>),
    PicturePlaced([u32; 2]),
    BuildingShader(&'a str),
    BuiltShader(&'a str, Duration),
    RefusedShader(&'a str, &'a str),
    FirstUse(&'a str),
    CardBusy(Duration),
    UnfinishedShader(&'a str),
    CardFinished(Duration),
    CardLost(&'a str),
    CardError(&'a str),
    Closed,
}

impl fmt::Display for Note<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mb = |bytes: u64| bytes >> 20;
        match *self {
            Self::Opened { version } => write!(f, "opened, version {version}"),
            Self::Card { name, api, driver } => write!(f, "graphics card {name}, {api}, driver {driver}"),
            Self::Surface { present, format } => write!(f, "canvas shown with {present}, {format}"),
            Self::Canvas(Canvas { zoom, drawing: [w, h], window: [ww, wh] }, memory) => {
                write!(f, "zoom {:.0}%, drawing {w}x{h}, window {ww}x{wh}", zoom * 100.)?;
                memory.map_or(Ok(()), |memory| write!(f, ", graphics memory {} of {} MB", mb(memory.used), mb(memory.offered)))
            }
            Self::PicturePlaced([w, h]) => write!(f, "picture placed, {w}x{h}"),
            Self::BuildingShader(name) => write!(f, "building shader {name}"),
            Self::BuiltShader(name, took) => write!(f, "built in {} ms: {name}", took.as_millis()),
            Self::RefusedShader(name, codes) => write!(f, "refused shader {name} {codes}"),
            Self::FirstUse(name) => write!(f, "first use of {name}"),
            Self::CardBusy(waited) => write!(f, "graphics card not answering for {} ms", waited.as_millis()),
            Self::UnfinishedShader(name) => write!(f, "  unfinished: {name}"),
            Self::CardFinished(waited) => write!(f, "graphics card answered after {} ms", waited.as_millis()),
            Self::CardLost(codes) => write!(f, "graphics card lost {codes}"),
            Self::CardError(codes) => write!(f, "graphics error {codes}"),
            Self::Closed => f.write_str("closed"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub lines: Vec<String>,
}

impl Run {
    fn read(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        File::open(path).ok()?.take(LINE as u64 * LINES).read_to_end(&mut bytes).ok()?;
        let mut records = bytes.chunks(LINE).filter_map(|record| {
            let (order, line) = std::str::from_utf8(record).ok()?.trim_end().split_once(' ')?;
            Some((order.parse::<u64>().ok()?, line.to_owned()))
        }).collect::<Vec<_>>();
        records.sort_by_key(|(order, _)| *order);
        (!records.is_empty()).then(|| Self { lines: records.into_iter().map(|(_, line)| line).collect() })
    }

    fn closed(&self) -> bool {
        self.lines.last().is_some_and(|line| line.ends_with(&format!(" {}", Note::Closed)))
    }
}

struct Line { text: String, shader: bool }

struct Records {
    file: Arc<File>,
    steps: u64,
    shaders: u64,
    canvas_due: Instant,
}

impl Records {
    fn create(path: &Path) -> io::Result<Self> {
        let mut file = File::create(path)?;
        file.write_all(&vec![b' '; LINE * LINES as usize])?;
        Ok(Self { file: Arc::new(file), steps: 0, shaders: 0, canvas_due: Instant::now() })
    }

    fn append(&mut self, lines: Vec<Line>) -> io::Result<Arc<File>> {
        for Line { text, shader } in lines {
            let slot = if shader { STEP_LINES + self.shaders % SHADER_LINES } else {
                self.steps.checked_sub(KEPT_FROM_START).map_or(self.steps, |later| KEPT_FROM_START + later % (STEP_LINES - KEPT_FROM_START))
            };
            let mut record = format!("{:08} {text}", self.steps + self.shaders);
            record.truncate(record.floor_char_boundary(LINE - 1));
            let mut record = record.into_bytes();
            record.resize(LINE - 1, b' ');
            record.push(b'\n');
            let mut file = &*self.file;
            file.seek(SeekFrom::Start(slot * LINE as u64))?;
            file.write_all(&record)?;
            *(if shader { &mut self.shaders } else { &mut self.steps }) += 1;
        }
        Ok(self.file.clone())
    }
}

#[derive(Default)]
struct Waiting {
    lines: Vec<Line>,
    canvas: Canvas,
    memory: Option<CardMemory>,
    windows: usize,
    closed: bool,
    card_lost: bool,
    keep: bool,
}

#[derive(Debug, PartialEq)]
enum Step { Wrote, Wait(Duration), Idle }

pub struct RunLog {
    directory: PathBuf,
    waiting: Mutex<Waiting>,
    records: Mutex<Option<Records>>,
    active: AtomicBool,
    following_shaders: AtomicBool,
    writer: OnceLock<Thread>,
}

static RUNNING: OnceLock<Arc<RunLog>> = OnceLock::new();

pub fn running() -> Option<&'static RunLog> {
    if cfg!(target_arch = "wasm32") { return None; }
    RUNNING.get().map(Arc::as_ref)
}

pub fn start(directory: PathBuf, version: &str) {
    let log = Arc::new(RunLog::new(directory));
    log.note(Note::Opened { version });
    if RUNNING.set(log.clone()).is_err() { return; }
    let _ = std::thread::Builder::new().name("capy-run-log".into()).spawn(move || {
        let _ = log.writer.set(std::thread::current());
        let _ = log.open();
        loop {
            match log.step(Instant::now()) {
                Step::Wrote => {}
                Step::Wait(delay) => std::thread::park_timeout(delay),
                Step::Idle => std::thread::park(),
            }
        }
    });
}

impl RunLog {
    fn new(directory: PathBuf) -> Self {
        Self { directory, waiting: Default::default(), records: Default::default(), active: Default::default(), following_shaders: Default::default(), writer: OnceLock::new() }
    }

    fn current(&self) -> PathBuf { self.directory.join("current.txt") }
    fn stopped(&self, age: usize) -> PathBuf { self.directory.join(format!("stopped-{age}.txt")) }

    fn open(&self) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        if Run::read(&self.current()).is_some_and(|run| !run.closed()) { self.keep()?; }
        *self.records.lock().unwrap() = Some(Records::create(&self.current())?);
        Ok(())
    }

    fn keep(&self) -> io::Result<()> {
        for age in (1..STOPPED_RUNS).rev() { let _ = fs::rename(self.stopped(age), self.stopped(age + 1)); }
        let mut kept = File::create(self.stopped(1))?;
        kept.write_all(&fs::read(self.current())?)?;
        kept.sync_data()
    }

    pub fn stopped_runs(&self) -> Vec<Run> {
        (1..=STOPPED_RUNS).filter_map(|age| Run::read(&self.stopped(age))).collect()
    }

    pub fn this_run(&self) -> Option<Run> { Run::read(&self.current()) }

    pub fn note(&self, note: Note<'_>) {
        let mut waiting = self.waiting.lock().unwrap();
        if waiting.closed { return; }
        match note {
            Note::CardLost(_) => waiting.card_lost = true,
            Note::Card { .. } => waiting.keep |= std::mem::take(&mut waiting.card_lost),
            _ => {}
        }
        waiting.lines.push(stamped(note));
        drop(waiting);
        self.wake();
    }

    pub fn note_before(&self, notes: &[Note<'_>]) {
        let mut waiting = self.waiting.lock().unwrap();
        if !waiting.closed { waiting.lines.extend(notes.iter().map(|note| stamped(*note))); }
        drop(waiting);
        let mut records = self.records.lock().unwrap();
        let Some(open) = records.as_mut() else { return self.wake(); };
        let lines = std::mem::take(&mut self.waiting.lock().unwrap().lines);
        let written = open.append(lines);
        if written.is_err() { *records = None; }
        drop(records);
        if let Ok(file) = written { let _ = file.sync_data(); }
    }

    pub fn drawing(&self, size: [u32; 2]) { self.waiting.lock().unwrap().canvas.drawing = size; }

    pub fn view(&self, zoom: f32, window: [u32; 2]) {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.canvas = Canvas { zoom, window, ..waiting.canvas };
        let resting = !waiting.closed && !self.active.swap(true, Ordering::AcqRel);
        drop(waiting);
        if resting { self.wake(); }
    }

    pub fn memory(&self, memory: Option<CardMemory>) { self.waiting.lock().unwrap().memory = memory; }

    pub fn follow_shaders(&self) { self.following_shaders.store(true, Ordering::Release); }
    pub fn follows_shaders(&self) -> bool { self.following_shaders.load(Ordering::Acquire) }

    pub fn window_opened(&self) {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.windows += 1;
        waiting.closed = false;
    }

    pub fn window_closed(&self) {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.windows = waiting.windows.saturating_sub(1);
        if waiting.windows > 0 { return; }
        waiting.closed = true;
        if !waiting.card_lost { waiting.lines.push(stamped(Note::Closed)); }
        self.active.store(false, Ordering::Release);
        drop(waiting);
        self.wake();
    }

    pub fn flush(&self) { self.note_before(&[]); }

    fn wake(&self) { if let Some(writer) = self.writer.get() { writer.unpark(); } }

    fn step(&self, now: Instant) -> Step {
        let mut records = self.records.lock().unwrap();
        let mut waiting = self.waiting.lock().unwrap();
        let mut lines = std::mem::take(&mut waiting.lines);
        let keep = std::mem::take(&mut waiting.keep);
        let Some(open) = records.as_mut() else { return Step::Idle; };
        if now >= open.canvas_due && self.active.swap(false, Ordering::AcqRel) {
            open.canvas_due = now + PACE;
            lines.push(stamped(Note::Canvas(waiting.canvas, waiting.memory)));
        }
        drop(waiting);
        if lines.is_empty() && !keep {
            return if self.active.load(Ordering::Acquire) { Step::Wait(open.canvas_due.saturating_duration_since(now)) } else { Step::Idle };
        }
        let written = open.append(lines);
        if written.is_err() { *records = None; }
        drop(records);
        let written = written.and_then(|file| file.sync_data());
        if keep { let _ = self.keep(); }
        written.map_or(Step::Idle, |()| Step::Wrote)
    }
}

fn stamped(note: Note<'_>) -> Line {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
    Line { text: format!("{} {note}", crate::dates::date_time(now)), shader: matches!(note, Note::BuildingShader(_) | Note::BuiltShader(..)) }
}

pub fn codes(message: &str) -> String {
    message.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| word.strip_prefix("0x")
        .is_some_and(|digits| (4..=16).contains(&digits.len()) && digits.bytes().all(|digit| digit.is_ascii_hexdigit())))
        .collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self { Self(std::env::temp_dir().join(format!("capy-run-log-{}", crate::PortableId::random()))) }
        fn log(&self) -> RunLog { let log = RunLog::new(self.0.clone()); log.open().unwrap(); log }
    }
    impl Drop for Folder { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    fn texts(run: &Run) -> Vec<&str> { run.lines.iter().map(|line| &line[24..]).collect() }
    fn drain(log: &RunLog, now: Instant) { while log.step(now) == Step::Wrote {} }

    #[test]
    fn a_shader_being_built_is_on_disk_before_the_build_starts() {
        let folder = Folder::new();
        let log = folder.log();
        log.note(Note::Opened { version: "1.2.0" });
        log.note_before(&[Note::BuildingShader("display mip reduction")]);
        assert_eq!(texts(&Run::read(&log.current()).unwrap()), ["opened, version 1.2.0", "building shader display mip reduction"]);
    }

    #[test]
    fn a_long_session_keeps_its_size_its_first_lines_and_its_latest_lines() {
        let folder = Folder::new();
        let log = folder.log();
        let count = LINES as u32 * 3;
        for size in 0..count {
            log.note(Note::PicturePlaced([size, 1]));
            log.note_before(&[Note::BuildingShader("brush"); 5]);
        }
        drain(&log, Instant::now());
        assert_eq!(fs::metadata(log.current()).unwrap().len(), LINES * LINE as u64);
        let run = log.this_run().unwrap();
        assert_eq!(run.lines.len(), LINES as usize);
        let placed = |size: u32| Note::PicturePlaced([size, 1]).to_string();
        let steps = texts(&run).into_iter().filter(|line| line.starts_with("picture")).collect::<Vec<_>>();
        assert_eq!(steps[..5], [placed(0), placed(1), placed(2), placed(3), placed(count - (STEP_LINES - KEPT_FROM_START) as u32)]);
        assert_eq!(steps.last(), Some(&&*placed(count - 1)));
        assert_eq!(texts(&run).last(), Some(&"building shader brush"));
    }

    #[test]
    fn a_failed_graphics_card_keeps_the_steps_before_it_once_however_long_the_run_goes_on() {
        let folder = Folder::new();
        let log = folder.log();
        let card = Note::Card { name: "GTX", api: "dx12", driver: "1" };
        log.note(card);
        log.note(Note::PicturePlaced([6000, 4000]));
        for _ in 0..2 { log.note(Note::CardLost("0x887a0006")); }
        log.note(card);
        for _ in 0..LINES * 2 {
            log.note(Note::PicturePlaced([1, 1]));
            drain(&log, Instant::now());
        }
        log.note(card);
        drain(&log, Instant::now());
        let kept = log.stopped_runs();
        assert_eq!(kept.len(), 1);
        assert_eq!(texts(&kept[0])[..4], ["graphics card GTX, dx12, driver 1", "picture placed, 6000x4000", "graphics card lost 0x887a0006", "graphics card lost 0x887a0006"]);
    }

    #[test]
    fn a_run_closed_after_its_graphics_card_failed_for_good_is_kept() {
        let folder = Folder::new();
        let log = folder.log();
        log.window_opened();
        log.note(Note::CardLost("0x887a0006"));
        log.window_closed();
        log.flush();
        let next = folder.log();
        assert_eq!(texts(&next.stopped_runs()[0]), ["graphics card lost 0x887a0006"]);
    }

    #[test]
    fn a_moving_canvas_is_noted_at_once_then_once_a_second_and_a_still_one_never() {
        let folder = Folder::new();
        let log = folder.log();
        let start = Instant::now();
        log.drawing([6000, 4000]);
        log.memory(Some(CardMemory { used: 412 << 20, offered: 680 << 20 }));
        for frame in 0..180 {
            log.view(1. + frame as f32 / 100., [1920, 1032]);
            let _ = log.step(start + Duration::from_millis(frame * 1000 / 60));
        }
        drain(&log, start + Duration::from_secs(3));
        let noted = log.this_run().unwrap().lines.len();
        assert_eq!(noted, 4, "one at the start of the zoom and one for each second of it");
        drain(&log, start + Duration::from_secs(60));
        assert_eq!(log.step(start + Duration::from_secs(60)), Step::Idle);
        assert_eq!(log.this_run().unwrap().lines.len(), noted, "a still canvas writes nothing");
        assert_eq!(texts(&log.this_run().unwrap())[0], "zoom 100%, drawing 6000x4000, window 1920x1032, graphics memory 412 of 680 MB");
    }

    #[test]
    fn only_runs_that_never_closed_are_kept_and_the_newest_three_of_them() {
        let folder = Folder::new();
        for version in ["1", "2", "3", "4"] {
            let log = folder.log();
            log.note_before(&[Note::Opened { version }]);
            drop(log);
            let closed = folder.log();
            closed.window_opened();
            closed.note_before(&[Note::Opened { version: "closed" }]);
            closed.window_closed();
            closed.flush();
        }
        let log = folder.log();
        let versions = log.stopped_runs().iter().map(|run| texts(run)[0].to_owned()).collect::<Vec<_>>();
        assert_eq!(versions, ["opened, version 4", "opened, version 3", "opened, version 2"]);
        assert_eq!(log.this_run(), None);
    }

    #[test]
    fn a_run_closes_with_its_last_window_and_opens_again_with_the_next_one() {
        let folder = Folder::new();
        let log = folder.log();
        let closed = || { log.flush(); log.this_run().is_some_and(|run| run.closed()) };
        log.window_opened();
        log.window_opened();
        log.window_closed();
        assert!(!closed(), "another window is still open");
        log.window_closed();
        log.view(1., [1920, 1032]);
        log.note(Note::FirstUse("a frame drawn while closing"));
        drain(&log, Instant::now());
        assert!(closed());
        log.window_opened();
        log.note(Note::FirstUse("a new window"));
        assert!(!closed());
    }

    #[test]
    fn a_folder_that_cannot_be_written_leaves_the_app_running_without_a_log() {
        let folder = Folder::new();
        fs::write(&folder.0, b"a file where the folder should be").unwrap();
        let log = RunLog::new(folder.0.join("run-log"));
        assert!(log.open().is_err());
        log.note(Note::Closed);
        log.note_before(&[Note::Closed]);
        assert_eq!(log.step(Instant::now()), Step::Idle);
        assert!(log.waiting.lock().unwrap().lines.is_empty());
        fs::remove_file(&folder.0).unwrap();
    }

    #[test]
    fn an_error_message_gives_only_its_codes() {
        assert_eq!(codes(r"C:\Users\Ana\cat.capy failed: The parameter is incorrect. (0x80070057)"), "0x80070057");
        assert_eq!(codes("Ana's drawing 0xZZZZ 0x1"), "");
    }
}
