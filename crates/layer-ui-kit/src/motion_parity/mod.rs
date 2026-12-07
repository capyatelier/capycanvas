use ctk::{Curve, SpringParams};

use crate::style_parity::rules::{fnv, production_files, production_lines};

mod rows;

pub(super) const EASE_OUT_CUBIC: [f32; 4] = [1.0 / 3.0, 1.0, 2.0 / 3.0, 1.0];
pub(super) const EASE_OUT_QUAD: [f32; 4] = [0.25, 0.46, 0.45, 0.94];
pub(super) const CSS_EASE_OUT: [f32; 4] = [0.0, 0.0, 0.58, 1.0];
pub(super) const CSS_EASE_IN_OUT: [f32; 4] = [0.42, 0.0, 0.58, 1.0];
pub(super) const LINEAR: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reference {
    Spring { damping: f32, mass: f32, stiffness: f32 },
    Timed { ms: f32, ease: [f32; 4] },
    Smooth { ms: f32 },
    Decay { per_second: f32 },
    Loop { ms: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ctk {
    Spring(SpringParams),
    Tween(Curve, f32),
    Decay(f32),
    Loop(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Travel { Opacity, Color, Outline, Offset(f32), FullSlide, Scale(f32), Position, Size }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pivot { None, Window, Own, Edge }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reduced { Snap, Fade, Critical }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Want { pub curve: Reference, pub travel: Travel, pub pivot: Pivot, pub overshoot: bool, pub reduced: Reduced }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Have { pub curve: Ctk, pub travel: Travel, pub pivot: Pivot, pub overshoot: bool, pub reduced: Reduced }

pub(super) enum Counterpart {
    Ctk(&'static str, fn() -> Have),
    Missing(&'static str),
    CtkOnly(&'static str),
    Deliberate(&'static str, fn() -> Have),
}

pub(super) struct Row {
    pub id: &'static str,
    pub gtk: &'static str,
    pub trigger: &'static str,
    pub want: Want,
    pub ctk: Counterpart,
}

pub(super) const fn want(curve: Reference, travel: Travel) -> Want { Want { curve, travel, pivot: Pivot::None, overshoot: false, reduced: Reduced::Snap } }
pub(super) const fn have(curve: Ctk, travel: Travel) -> Have { Have { curve, travel, pivot: Pivot::None, overshoot: false, reduced: Reduced::Snap } }

fn bezier([x1, y1, x2, y2]: [f32; 4], x: f32) -> f32 {
    let cubic = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..40 {
        let mid = (low + high) * 0.5;
        if cubic(x1, x2, mid) < x { low = mid } else { high = mid }
    }
    cubic(y1, y2, (low + high) * 0.5)
}

fn adw_spring(damping_ratio: f32, mass: f32, stiffness: f32, t: f32) -> f32 {
    let (damping, x0) = (damping_ratio * 2.0 * (mass * stiffness).sqrt(), -1.0f32);
    let (beta, omega0) = (damping / (2.0 * mass), (stiffness / mass).sqrt());
    let envelope = (-beta * t).exp();
    let x = if (beta - omega0).abs() < 1e-4 {
        envelope * (x0 + beta * x0 * t)
    } else if beta < omega0 {
        let omega1 = (omega0 * omega0 - beta * beta).sqrt();
        envelope * (x0 * (omega1 * t).cos() + (beta * x0 / omega1) * (omega1 * t).sin())
    } else {
        let omega2 = (beta * beta - omega0 * omega0).sqrt();
        envelope * (x0 * (omega2 * t).cosh() + (beta * x0 / omega2) * (omega2 * t).sinh())
    };
    1.0 + x
}

fn reference_at(curve: Reference, seconds: f32) -> f32 {
    match curve {
        Reference::Spring { damping, mass, stiffness } => adw_spring(damping, mass, stiffness, seconds),
        Reference::Timed { ms, ease } => if ms <= 0.0 { 1.0 } else { bezier(ease, (seconds * 1000.0 / ms).clamp(0.0, 1.0)) },
        Reference::Smooth { ms } => { let x = (seconds * 1000.0 / ms).clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) }
        Reference::Decay { per_second } => 1.0 - (-per_second * seconds).exp(),
        Reference::Loop { ms } => (seconds * 1000.0 / ms).fract(),
    }
}

fn ctk_at(curve: Ctk, seconds: f32) -> f32 {
    match curve {
        Ctk::Spring(params) => 1.0 - params.curve().spring_state(1.0, 0.0, seconds).map_or(0.0, |(displacement, _)| displacement),
        Ctk::Tween(curve, ms) => if ms <= 0.0 { 1.0 } else { curve.sample((seconds * 1000.0 / ms).clamp(0.0, 1.0)) },
        Ctk::Decay(per_second) => 1.0 - (-per_second * seconds).exp(),
        Ctk::Loop(ms) => (seconds * 1000.0 / ms).fract(),
    }
}

pub(super) fn mismatch(want: &Want, have: &Have) -> Option<String> {
    let span = match want.curve { Reference::Spring { .. } => 1.0, Reference::Timed { ms, .. } | Reference::Smooth { ms } | Reference::Loop { ms } => ms / 1000.0 * 1.5, Reference::Decay { .. } => 1.0 };
    let worst = (0..=48).map(|step| span * step as f32 / 48.0)
        .map(|t| ((reference_at(want.curve, t) - ctk_at(have.curve, t)).abs(), t)).fold((0.0f32, 0.0f32), |a, b| if b.0 > a.0 { b } else { a });
    let mut why = Vec::new();
    let exact = match (want.curve, have.curve) {
        (Reference::Spring { damping, mass, stiffness }, Ctk::Spring(params)) =>
            (damping - params.damping_ratio).abs() <= 0.005 && ((stiffness / mass) / (params.stiffness / params.mass) - 1.0).abs() <= 0.01,
        (Reference::Timed { ms, .. } | Reference::Smooth { ms } | Reference::Loop { ms }, Ctk::Tween(_, have) | Ctk::Loop(have)) => (ms - have).abs() <= 1.0,
        (Reference::Decay { per_second }, Ctk::Decay(have)) => (per_second / have - 1.0).abs() <= 0.01,
        _ => false,
    };
    if !exact || worst.0 > 0.01 { why.push(format!("curve {:?} vs {:?} differs by {:.2} at {:.0} ms", want.curve, have.curve, worst.0, worst.1 * 1000.0)); }
    if want.travel != have.travel { why.push(format!("travel {:?} vs {:?}", want.travel, have.travel)); }
    if want.pivot != have.pivot { why.push(format!("pivot {:?} vs {:?}", want.pivot, have.pivot)); }
    if want.overshoot != have.overshoot { why.push(format!("overshoot {} vs {}", want.overshoot, have.overshoot)); }
    if want.reduced != have.reduced { why.push(format!("reduced motion {:?} vs {:?}", want.reduced, have.reduced)); }
    (!why.is_empty()).then(|| why.join("; "))
}

const SITES: &str = include_str!("sites.tsv");
const STYLESHEETS: &str = include_str!("stylesheets.tsv");
const MOTION_MARKERS: [&str; 22] = [
    "TimedAnimation::new", "SpringAnimation::new", "SpringParams::new", "add_tick_callback(", "RevealerTransitionType::", "StackTransitionType::",
    "transition_duration(", "NavigationView::new", "NavigationSplitView::builder", "set_presentation_mode(", "Spinner::new", "ProgressBar::new",
    "AlertDialog::new", "adw::Dialog::new", "adw::Dialog::builder", "Popover::new", "PopoverMenu::from_model", "kinetic_scrolling", "overlay_scrolling",
    "Revealer::new", "Revealer::builder", "Stack::builder",
];
const SITE_EXCLUSIONS: [&str; 7] = ["x:poll", "x:layout-wait", "x:frame-schedule", "x:capture", "x:no-motion", "x:input-driven", "x:shared-policy"];
const STYLE_EXCLUSIONS: [&str; 2] = ["x:widget-unused", "x:no-motion"];

fn motion_sites() -> Vec<String> {
    let mut sites = Vec::new();
    for (file, text) in production_files() {
        let mut seen = std::collections::BTreeMap::<u64, usize>::new();
        for line in production_lines(&text).into_iter().filter(|line| MOTION_MARKERS.iter().any(|marker| line.contains(marker))) {
            let hash = fnv(line);
            let count = seen.entry(hash).or_default();
            sites.push(format!("{file}\t{hash:016x}\t{count}"));
            *count += 1;
        }
    }
    sites
}

fn app_css_sites() -> Vec<String> {
    let css = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/layer-linux/src/style.css")).unwrap();
    css.lines().filter(|line| ["transition", "animation", "@keyframes"].iter().any(|word| line.contains(word)))
        .map(|line| format!("style.css\t{:016x}", fnv(line.trim()))).collect()
}

fn table(text: &str) -> Vec<Vec<&str>> { text.lines().map(|line| line.split('\t').collect()).collect() }

fn known(disposition: &str, ids: &[&str], exclusions: &[&str]) -> bool {
    exclusions.contains(&disposition) || disposition.strip_prefix("rows:").is_some_and(|prefix| ids.iter().any(|id| id.starts_with(prefix)))
}

const PINNED_FAILING: usize = 35;
const PINNED_DELIBERATE: usize = 5;

#[test]
fn every_gtk_animation_row_matches_ctk_motion_or_is_pinned() {
    let rows = rows::all();
    let mut failing = Vec::new();
    let mut deliberate = Vec::new();
    for row in &rows {
        match &row.ctk {
            Counterpart::Ctk(site, have) => if let Some(why) = mismatch(&row.want, &have()) { failing.push(format!("{} on {} ({}; ctk {site}): {why}", row.id, row.trigger, row.gtk)); },
            Counterpart::Missing(reason) => failing.push(format!("{} on {} ({}): ctk does not animate: {reason}", row.id, row.trigger, row.gtk)),
            Counterpart::Deliberate(reason, have) => if let Some(why) = mismatch(&row.want, &have()) { deliberate.push(format!("{} ({}): {why} [{reason}]", row.id, row.gtk)); },
            Counterpart::CtkOnly(reason) => assert!(!reason.is_empty(), "{} needs a ctk-only justification", row.id),
        }
    }
    let ctk_only = rows.iter().filter(|row| matches!(row.ctk, Counterpart::CtkOnly(_))).count();
    let (sites, styles) = (table(SITES), table(STYLESHEETS));
    let excluded = sites.iter().chain(styles.iter()).filter(|entry| entry.last().is_some_and(|d| d.starts_with("x:"))).count();
    let coverage = format!("{} reference sites ({} GTK code, {} stylesheet), {} rows ({} failing, {} deliberate, {} ctk-only), {excluded} justified exclusions",
        sites.len() + styles.len(), sites.len(), styles.len(), rows.len(), failing.len(), deliberate.len(), ctk_only);
    assert!(failing.len() == PINNED_FAILING && deliberate.len() == PINNED_DELIBERATE,
        "{coverage}; pins are {PINNED_FAILING} failing and {PINNED_DELIBERATE} deliberate, and only shrink\nfailing:\n{}\ndeliberate:\n{}", failing.join("\n"), deliberate.join("\n"));
}

#[test]
fn every_gtk_animation_site_and_stylesheet_transition_has_a_disposition() {
    let ids: Vec<&str> = rows::all().iter().map(|row| row.id).collect();
    let sites = table(SITES);
    let keys: Vec<String> = sites.iter().map(|entry| entry[..3].join("\t")).collect();
    assert_eq!(motion_sites(), keys, "animation call sites in the GTK app differ from sites.tsv");
    for entry in &sites { assert!(known(entry[3], &ids, &SITE_EXCLUSIONS), "{} {} has no audited disposition ({})", entry[0], entry[1], entry[3]); }
    let styles = table(STYLESHEETS);
    let app: Vec<String> = styles.iter().filter(|entry| entry[0] == "style.css").map(|entry| entry[..2].join("\t")).collect();
    assert_eq!(app_css_sites(), app, "transitions in the GTK style.css differ from stylesheets.tsv");
    for entry in &styles { assert!(known(entry[entry.len() - 1], &ids, &STYLE_EXCLUSIONS), "{} {} has no audited disposition", entry[0], entry[1]); }
}

#[test]
fn reference_samplers_match_the_formulas_they_cite() {
    assert!((bezier(EASE_OUT_CUBIC, 0.5) - (1.0 - 0.5f32.powi(3))).abs() < 1e-3);
    assert!((adw_spring(1.0, 1.0, 100.0, 0.1) - (1.0 - (-1.0f32).exp() * 2.0)).abs() < 1e-3, "critically damped: 1 - (1 + wt) e^-wt");
    assert!(adw_spring(0.62, 1.0, 500.0, 0.18) > 1.05, "an underdamped open spring overshoots by about 8 %");
    let ids: Vec<&str> = rows::all().iter().map(|row| row.id).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "duplicate row ids");
}
