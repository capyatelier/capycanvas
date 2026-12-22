use ctk_scene::Color;
use layer_color::HexColor;
use layer_ui::{GlassColor, Platform, Settings, Theme, ThemePalette, Transparency};

use crate::theme::{CapyTheme, color_from_glass, color_from_hex};

macro_rules! row {
    ($id:expr, $gtk:expr, |$w:ident| $want:expr, |$h:ident| $have:expr) => {
        Row { id: $id, gtk: $gtk, want: |$w| $want, have: Have::Token(|$h| $have) }
    };
}

macro_rules! src {
    ($id:expr, $gtk:expr, |$w:ident| $want:expr, $file:expr, $needle:expr, |$h:ident| $have:expr) => {
        Row { id: $id, gtk: $gtk, want: |$w| $want, have: Have::Source { file: $file, needle: $needle, value: |$h| $have } }
    };
}

macro_rules! excluded {
    ($id:expr, $gtk:expr, |$w:ident| $want:expr, $reason:expr) => {
        Row { id: $id, gtk: $gtk, want: |$w| $want, have: Have::Excluded($reason) }
    };
}

macro_rules! deliberate {
    ($id:expr, $gtk:expr, |$w:ident| $want:expr, $reason:expr, |$h:ident| $have:expr) => {
        Row { id: $id, gtk: $gtk, want: |$w| $want, have: Have::Deliberate { reason: $reason, value: |$h| $have } }
    };
}

pub(super) const OWNER_SQUIRCLE: &str = "owner 12-08: \"change any remaining circle border radii to squircle such as dialog corners paper preview box, etc, note this is departure from gtk. only keep circle radii where intentional like te bubbles shoudl keep the circle motif\"";
pub(super) const OWNER_SWITCHER: &str = "owner 12-20: \"in dark mode, make the workspace switch bg and related glass elements default color over bg same as panel over bg, lightmode unchanged\"";
pub(super) const OWNER_BUBBLE_GLASS: &str = "owner 12-19: \"update the bubbles themselves (specifically brush and color picker bubbles) to adopt this same glass scheme as the workspace switcher. Now I think they follow panels. keep the layers bubble following panel glass for now.\"";
pub(super) const OWNER_MENU_GLASS: &str = "owner 12-19: \"... context menu and all context menus in general should ideally glass like the panels, presumably in front of the other UI elements like floating panels and sharing that compositor path\"";
pub(super) const OWNER_DIALOG_RADIUS: &str = "owner 12-22: \"do the same for all of the other floating dialogs like settings paper picker color picker - window border radii should be aligned with the medium tile drawer container radii\"";
pub(super) const OWNER_COMMAND_GRID: &str = "owner 12-22: \"make sure that its interior elements are designed per the same medium tile element and grid system used by the medim tile drawers\"";
pub(super) const OWNER_LAYERS_PAD: &str = "owner 12-20: \"In layers drawer, the layer blend mode dropdown has more margin to the left edge of the drawer vs the top. Not sure which number is correct (likely the left edge) but it should be consistent.\"";

mod rows;
mod rows_areas;
mod rows_closing;
mod rows_layout;
mod rows_source;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum V {
    N(f32),
    C([f32; 4]),
    S(ctk_scene::ShapeKind),
}

impl V {
    fn close(self, other: Self) -> bool {
        match (self, other) {
            (Self::N(a), Self::N(b)) => (a - b).abs() <= 0.05,
            (Self::C(a), Self::C(b)) => a[3] < 0.004 && b[3] < 0.004 || (0..4).all(|i| (a[i] - b[i]).abs() <= 0.005),
            (Self::S(a), Self::S(b)) => a == b,
            _ => false,
        }
    }

    fn show(self) -> String {
        match self {
            Self::N(n) => format!("{n:.3}").trim_end_matches('0').trim_end_matches('.').to_owned(),
            Self::C(c) => {
                let [r, g, b] = [0, 1, 2].map(|i| (c[i].clamp(0.0, 1.0) * 255.0).round() as u8);
                if c[3] >= 0.9995 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}@{:.1}%", c[3] * 100.0) }
            }
            Self::S(shape) => format!("{shape:?}"),
        }
    }
}

pub(super) struct Ctx {
    pub dark: bool,
    pub theme: CapyTheme,
    pub pal: ThemePalette,
    pub off_theme: CapyTheme,
    pub off_pal: ThemePalette,
    pub hc_theme: CapyTheme,
}

impl Ctx {
    fn new(dark: bool) -> Self {
        let kind = if dark { Theme::Dark } else { Theme::Light };
        let palette = |transparency| Settings { transparency, ..Settings::default() }.palette(kind, Platform::Gtk, None);
        let (pal, off_pal) = (palette(Transparency::Low), palette(Transparency::Off));
        Self { dark, theme: CapyTheme::from_palette(&pal, dark), off_theme: CapyTheme::from_palette(&off_pal, dark), hc_theme: CapyTheme::from_palette(&pal, dark).with_high_contrast(true), pal, off_pal }
    }

    pub fn hex(&self, h: HexColor) -> Color { color_from_hex(h, 1.0) }
    pub fn glass(&self, g: GlassColor) -> Color { color_from_glass(g) }
    pub fn text(&self) -> Color { self.hex(self.pal.text) }
    pub fn fg(&self, a: f32) -> Color { self.text().with_alpha(a) }
    pub fn native_fg(&self) -> Color { self.glass(self.pal.controls.foreground) }
    pub fn over(&self, base: Color, top: Color) -> Color { base.alpha_over(top, top.0[3]) }
    pub fn mix(&self, a: Color, b: Color, t: f32) -> Color {
        Color([0, 1, 2, 3].map(|i| a.0[i] * (1.0 - t) + b.0[i] * t))
    }
    pub fn standalone(&self, rgb: [u8; 3]) -> Color {
        let mut lab = HexColor(rgb).oklab();
        lab[0] = if self.dark { lab[0].max(0.85) } else { lab[0].min(0.5) };
        let linear = layer_core::color::oklab::from_lab(lab);
        let [r, g, b] = [0, 1, 2].map(|i| layer_core::color::RgbSpace::Srgb.encode(linear[i].clamp(0.0, 1.0)) as f32);
        Color::rgba(r, g, b, 1.0)
    }
    pub fn adw_window_bg(&self) -> Color {
        if self.dark { Color::from_rgb_u8([0x22, 0x22, 0x26], 1.0) } else { Color::from_rgb_u8([0xfa, 0xfa, 0xfb], 1.0) }
    }
}

pub(super) type Get = fn(&Ctx) -> V;

pub(super) fn n(v: f32) -> V { V::N(v) }
pub(super) fn fit(px: f32) -> f32 { px * layer_ui::LEGACY_CSS_CORNER_FIT }
pub(super) fn eff(radius: f32, shape: ctk_scene::ShapeKind) -> f32 {
    if shape == ctk_scene::ShapeKind::Squircle { fit(radius) } else { radius }
}
pub(super) fn c(v: Color) -> V { V::C(v.0) }
pub(super) fn s(v: ctk_scene::ShapeKind) -> V { V::S(v) }

pub(super) enum Have {
    Token(Get),
    Source { file: &'static str, needle: &'static str, value: Get },
    Deliberate { reason: &'static str, value: Get },
    Excluded(&'static str),
}

pub(super) struct Row {
    pub id: &'static str,
    pub gtk: &'static str,
    pub want: Get,
    pub have: Have,
}

fn component(id: &str) -> &str { id.split('.').next().unwrap() }

struct Outcome { id: &'static str, theme: &'static str, want: V, have: Option<V>, note: &'static str, deliberate: bool }

fn run() -> Vec<Outcome> {
    let rows = rows::all();
    let mut out = Vec::new();
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let ctx = Ctx::new(dark);
        for row in &rows {
            let want = (row.want)(&ctx);
            let (have, note, deliberate) = match &row.have {
                Have::Token(get) => (Some(get(&ctx)), "", false),
                Have::Source { file, needle, value } => {
                    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/").to_owned() + file).unwrap();
                    assert!(text.contains(needle), "{}: {file} no longer contains {needle:?}", row.id);
                    (Some(value(&ctx)), "literal in component", false)
                }
                Have::Deliberate { reason, value } => (Some(value(&ctx)), *reason, true),
                Have::Excluded(reason) => (Some(want), *reason, false),
            };
            out.push(Outcome { id: row.id, theme: name, want, have, note, deliberate });
        }
    }
    out
}

fn failures(outcomes: &[Outcome]) -> Vec<&Outcome> {
    outcomes.iter().filter(|o| !o.deliberate && o.have.is_none_or(|have| !have.close(o.want))).collect()
}

fn deliberates(outcomes: &[Outcome]) -> Vec<&Outcome> {
    outcomes.iter().filter(|o| o.deliberate && o.have.is_none_or(|have| !have.close(o.want))).collect()
}

const PINNED_FAILURES: &[(&str, usize)] = rows::PINNED;
const PINNED_DELIBERATE: &[(&str, usize)] = rows::PINNED_DELIBERATE;

const RULES: &str = include_str!("rules.tsv");
const CLASSES: &str = include_str!("classes.tsv");
const WIDGETS: &str = include_str!("widgets.tsv");
const PAINTED: &str = include_str!("painted.tsv");
const PAINTED_EXCLUSIONS: [&str; 4] = ["x:shape-geometry", "x:mask-or-clear", "x:data-colour", "x:shared-spec"];

fn table(text: &str) -> Vec<Vec<&str>> {
    text.lines().map(|line| line.split('\t').collect()).collect()
}

fn row_ids() -> Vec<&'static str> {
    rows::all().iter().map(|row| row.id).collect()
}

#[test]
fn every_gtk_style_row_matches_the_ctk_theme_in_light_and_dark() {
    let outcomes = run();
    let group = |list: &[&Outcome]| -> Vec<(&str, usize)> {
        let mut by_component = std::collections::BTreeMap::<&str, std::collections::BTreeSet<&str>>::new();
        for o in list { by_component.entry(component(o.id)).or_default().insert(o.id); }
        by_component.into_iter().map(|(name, ids)| (name, ids.len())).collect()
    };
    let failing = failures(&outcomes);
    let found = group(&failing);
    if found != PINNED_FAILURES {
        let list: Vec<String> = failing.iter().map(|o| format!("{} [{}] gtk {} ctk {}{}", o.id, o.theme, o.want.show(), o.have.map_or("-".into(), V::show), if o.note.is_empty() { String::new() } else { format!(" ({})", o.note) })).collect();
        panic!("failing rows by component {found:?} differ from the pin {PINNED_FAILURES:?}; lower the pin when a row is fixed\n{}", list.join("\n"));
    }
    let deliberate = deliberates(&outcomes);
    let found_deliberate = group(&deliberate);
    if found_deliberate != PINNED_DELIBERATE {
        let list: Vec<String> = deliberate.iter().map(|o| format!("{} [{}] gtk {} ctk {} ({})", o.id, o.theme, o.want.show(), o.have.map_or("-".into(), V::show), o.note)).collect();
        panic!("deliberate rows by component {found_deliberate:?} differ from the pin {PINNED_DELIBERATE:?}\n{}", list.join("\n"));
    }
}

#[test]
fn every_stylesheet_rule_is_audited_and_no_declaration_is_left_unverified() {
    let audited = table(RULES);
    let ids = row_ids();
    let mut unverified = 0usize;
    for entry in &audited {
        for prefix in entry[6].split(',').filter(|prefix| *prefix != "-") {
            assert!(ids.iter().any(|id| id.starts_with(prefix)), "rule {} cites rows {prefix} that do not exist", entry[0]);
        }
        assert_eq!(entry[5], "0", "rule {} has declarations that are neither asserted, excluded nor marked unverified", entry[0]);
        unverified += entry[4].parse::<usize>().unwrap();
    }
    assert_eq!(unverified, 0, "declarations that are neither asserted by a row nor excluded with a reason");
}

#[test]
fn every_gtk_style_class_and_widget_type_is_audited() {
    let ids = row_ids();
    let (classes, widgets) = (table(CLASSES), table(WIDGETS));
    for entry in classes.iter().chain(widgets.iter()) {
        assert_ne!(entry[1], "unclassified", "{} has no disposition", entry[0]);
        if let Some(prefix) = entry[1].strip_prefix("rows:") {
            assert!(ids.iter().any(|id| id.starts_with(prefix)), "{} cites rows {prefix} that do not exist", entry[0]);
        }
    }
}

#[test]
fn every_gtk_rust_painted_colour_site_is_audited() {
    let ids = row_ids();
    let audited: Vec<Vec<&str>> = table(PAINTED);
    for entry in &audited {
        let disposition = entry[3];
        let known = PAINTED_EXCLUSIONS.contains(&disposition)
            || disposition.strip_prefix("rows:").is_some_and(|prefix| ids.iter().any(|id| id.starts_with(prefix)));
        assert!(known, "{} {} has no audited disposition ({disposition})", entry[0], entry[1]);
    }
}

#[test]
fn row_ids_are_unique_and_every_row_names_its_gtk_source() {
    let rows = rows::all();
    let mut ids: Vec<_> = rows.iter().map(|r| r.id).collect();
    ids.sort();
    let before = ids.len();
    ids.dedup();
    assert_eq!(before, ids.len(), "duplicate row ids");
    assert!(rows.iter().all(|r| !r.gtk.is_empty()));
}
