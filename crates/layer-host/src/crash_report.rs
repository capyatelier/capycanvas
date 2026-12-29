use layer_core::{dates::date_time, run_log::{Run, RunLog, codes}};
use std::fmt::Write;

pub const DAYS: u64 = 30;
const LISTED_EVENTS: usize = 100;
const GRAPHICS_PHRASES: [&str; 7] = ["SM Warp Exception", "SM Global Exception", "Graphics Exception", "MMU Fault", "Reset TDR", "Restarting TDR", "GPU has fallen off the bus"];

pub struct Record<'a> {
    pub source: &'a str,
    pub id: u32,
    pub time_ms: u64,
    pub values: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    when: String,
    text: String,
    report: Option<String>,
}

#[derive(Default)]
pub struct System {
    pub facts: Vec<(&'static str, String)>,
    pub events: Vec<Event>,
}

fn number(value: &str) -> Option<u64> {
    value.strip_prefix("0x").map_or_else(|| value.parse().ok(), |digits| u64::from_str_radix(digits, 16).ok())
}

fn file_name(value: &str) -> &str {
    let name = value.rsplit(['\\', '/']).next().unwrap_or_default();
    let known = [".dll", ".exe", ".sys"].iter().any(|end| name.to_ascii_lowercase().ends_with(end));
    if known && name.len() <= 40 { name } else { "another file" }
}

fn dump_time(values: &[String]) -> Option<String> {
    let digits = |text: &str, count: usize| text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit());
    values.iter().filter_map(|value| value.split(".dmp").next()).find_map(|name| {
        let mut parts = name.split('-').skip(1);
        let [date, time] = [parts.next()?, parts.next()?];
        (digits(date, 8) && digits(time, 4)).then(|| format!("{}-{}-{} {}:{} (this computer's clock)", &date[..4], &date[4..6], &date[6..], &time[..2], &time[2..]))
    })
}

impl Event {
    pub fn read(record: &Record<'_>, app: &str) -> Option<Self> {
        let value = |index: usize| record.values.get(index).map_or("", String::as_str);
        let hex = |text: &str| u64::from_str_radix(text.trim_start_matches("0x"), 16).ok();
        let (mut when, mut report) = (date_time(record.time_ms), None);
        let text = match (record.source, record.id) {
            ("Microsoft-Windows-Kernel-Power", 41) => {
                let held = number(value(6)).is_some_and(|time| time != 0);
                match number(value(0)).filter(|code| *code != 0) {
                    Some(code) => format!("Windows restarted after a stop error, code {code:#x}"),
                    None if held => "Windows restarted without shutting down: power button held, no stop error recorded".into(),
                    None => "Windows restarted without shutting down, no stop error recorded".into(),
                }
            }
            ("Microsoft-Windows-WER-SystemErrorReporting", 1001) => format!("Windows saved a stop error, code {}", codes(value(0)).split(' ').next().unwrap_or_default()),
            ("Display", 4101) => "Graphics driver stopped answering and was reset".into(),
            ("nvlddmkm" | "amdkmdag" | "amdwddmg" | "igfx" | "igfxn", id) => {
                let phrase = GRAPHICS_PHRASES.iter().find(|phrase| record.values.iter().any(|value| value.contains(**phrase)));
                format!("Graphics driver reported event {id}{}", phrase.map_or_else(String::new, |phrase| format!(", {phrase}")))
            }
            ("Microsoft-Windows-WHEA-Logger", id) => format!("Hardware error, event {id}"),
            ("volmgr", id @ (46 | 161 | 162)) => format!("Windows could not save a crash dump, event {id}"),
            ("Windows Error Reporting", 1001) if value(2) == "LiveKernelEvent" => {
                report = Some(value(19).to_owned()).filter(|id| !id.is_empty());
                when = dump_time(record.values).unwrap_or(when);
                format!("Windows recorded a hardware or graphics timeout, code {:#x}", hex(value(5))?)
            }
            ("Application Error", 1000) if value(0).eq_ignore_ascii_case(app) =>
                format!("Capy Canvas stopped in {}, code {:#x}", file_name(value(3)), hex(value(6))?),
            ("Application Hang", 1002) if value(0).eq_ignore_ascii_case(app) => "Capy Canvas stopped answering".into(),
            _ => return None,
        };
        Some(Self { when, text, report })
    }
}

fn listed(events: &[Event]) -> Vec<&Event> {
    let mut events = events.iter().collect::<Vec<_>>();
    events.sort_by(|a, b| a.when.cmp(&b.when));
    let mut seen = std::collections::BTreeSet::new();
    events.retain(|event| event.report.as_ref().is_none_or(|report| seen.insert(report)));
    events.split_off(events.len().saturating_sub(LISTED_EVENTS))
}

pub fn compose(details: &str, system: &System, log: Option<&RunLog>, now_ms: u64) -> String {
    let (stopped, this) = log.map_or_else(Default::default, |log| { log.flush(); (log.stopped_runs(), log.this_run()) });
    write(details, system, &stopped, this.as_ref(), now_ms)
}

fn write(details: &str, system: &System, stopped: &[Run], this: Option<&Run>, now_ms: u64) -> String {
    let mut text = format!("Capy Canvas crash report, {} UTC\nTimes are UTC unless noted.\n\nTHIS COMPUTER\n{details}\n", date_time(now_ms));
    for (name, value) in &system.facts { let _ = writeln!(text, "{name}: {value}"); }
    let _ = writeln!(text, "\nWHAT THE SYSTEM RECORDED IN THE LAST {DAYS} DAYS");
    let events = listed(&system.events);
    if events.is_empty() { text.push_str("Nothing about a crash.\n"); }
    for event in events { let _ = writeln!(text, "{} {}", event.when, event.text); }
    text.push_str("\nWHAT CAPY CANVAS WAS DOING WHEN IT STOPPED OR THE GRAPHICS CARD FAILED, NEWEST FIRST\n");
    if stopped.is_empty() { text.push_str("No unexpected stop or graphics card failure recorded.\n"); }
    let mut run = |title: &str, run: &Run| { let _ = writeln!(text, "{title}\n{}\n", run.lines.join("\n")); };
    for (index, stopped) in stopped.iter().enumerate() { run(&format!("Failure {}", index + 1), stopped); }
    if let Some(this) = this { run("This run", this); }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    fn event(source: &str, id: u32, time_ms: u64, values: &[&str]) -> Option<Event> {
        let values = values.iter().map(|value| value.to_string()).collect::<Vec<_>>();
        Event::read(&Record { source, id, time_ms, values: &values }, "CapyCanvas.exe")
    }
    fn timeout(time_ms: u64, report: &str, dump: &str) -> Event {
        let mut values = [""; 23];
        (values[2], values[5], values[19]) = ("LiveKernelEvent", "141", report);
        values[15] = dump;
        event("Windows Error Reporting", 1001, time_ms, &values).unwrap()
    }

    #[test]
    fn a_restart_tells_a_stop_error_from_a_held_power_button_and_from_nothing_recorded() {
        let restart = |code, button| event("Microsoft-Windows-Kernel-Power", 41, 0, &[code, "0x0", "0x0", "0x0", "0x0", "0", button]).unwrap().text;
        assert_eq!(restart("278", "0"), "Windows restarted after a stop error, code 0x116");
        assert_eq!(restart("0", "134385831404451979"), "Windows restarted without shutting down: power button held, no stop error recorded");
        assert_eq!(restart("0", "0"), "Windows restarted without shutting down, no stop error recorded");
    }

    #[test]
    fn a_timeout_windows_reports_again_every_day_is_listed_once_at_the_time_it_happened() {
        let dump = r"\\?\C:\WINDOWS\LiveKernelReports\WATCHDOG\WATCHDOG-19691231-1848.dmp";
        let system = System { events: vec![timeout(9 * HOUR, "a", dump), timeout(5 * HOUR, "a", dump), timeout(7 * HOUR, "b", r"C:\Users\Ana-Lee-Kim\x.dmp"),
            timeout(8 * HOUR, "b", "")], ..Default::default() };
        let text = write("", &system, &[], None, 0);
        assert_eq!(text.lines().filter(|line| line.contains("timeout")).collect::<Vec<_>>(), [
            "1969-12-31 18:48 (this computer's clock) Windows recorded a hardware or graphics timeout, code 0x141",
            "1970-01-01 07:00:00.000 Windows recorded a hardware or graphics timeout, code 0x141"]);
    }

    #[test]
    fn nothing_private_that_windows_records_reaches_the_report() {
        let private = r"C:\Users\Ana\Secret drawing.capy";
        let events = [
            event("Microsoft-Windows-WER-SystemErrorReporting", 1001, 0, &["0x00000116 (0xffff, 0x0)", r"C:\Users\Ana\MEMORY.DMP", "id"]),
            event("Display", 4101, 0, &["nvlddmkm", private]),
            event("nvlddmkm", 13, 0, &[r"\Device\Video3", "Graphics SM Warp Exception on (GPC 0, TPC 0, SM 0): Ana"]),
            event("Microsoft-Windows-WHEA-Logger", 17, 0, &[private]),
            event("Application Error", 1000, 0, &["CapyCanvas.exe", "1.2", "", "nvwgf2umx.dll", "32", "", "c0000005", "1f", "", "", private, private]),
            event("Application Error", 1000, 0, &["CapyCanvas.exe", "1.2", "", private, "32", "", "c0000005"]),
            event("Application Hang", 1002, 0, &["CapyCanvas.exe", private]),
        ].into_iter().map(Option::unwrap).collect::<Vec<_>>();
        assert_eq!(events[0].text, "Windows saved a stop error, code 0x00000116");
        assert_eq!(events[2].text, "Graphics driver reported event 13, SM Warp Exception");
        assert_eq!(events[4].text, "Capy Canvas stopped in nvwgf2umx.dll, code 0xc0000005");
        let text = write("", &System { events, ..Default::default() }, &[], None, 0);
        for word in ["Ana", "Secret", "Users", ".DMP", "GPC"] { assert!(!text.contains(word), "{word}: {text}"); }
        assert_eq!(event("Application Error", 1000, 0, &["Banking.exe", "1", "", "ntdll.dll", "", "", "c0000005"]), None, "another program's crash is not ours to tell");
        assert_eq!(event("Service Control Manager", 7036, 0, &[private]), None);
    }

    #[test]
    fn the_report_lists_the_computer_then_the_system_then_the_runs() {
        let run = |line: &str| Run { lines: vec![line.into()] };
        let system = System { facts: vec![("Windows", "10.0.19045.5011".into())], events: Vec::new() };
        assert_eq!(write("Version: 1.2.0", &system, &[run("building shader display mip reduction")], Some(&run("opened, version 1.2.0")), 0), "\
Capy Canvas crash report, 1970-01-01 00:00:00.000 UTC
Times are UTC unless noted.

THIS COMPUTER
Version: 1.2.0
Windows: 10.0.19045.5011

WHAT THE SYSTEM RECORDED IN THE LAST 30 DAYS
Nothing about a crash.

WHAT CAPY CANVAS WAS DOING WHEN IT STOPPED OR THE GRAPHICS CARD FAILED, NEWEST FIRST
Failure 1
building shader display mip reduction

This run
opened, version 1.2.0

");
    }
}
