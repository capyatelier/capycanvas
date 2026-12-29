use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::{fs, path::{Path, PathBuf}, str::FromStr};

const KIT_MODEL_TYPES: &[&str] = &["UiSnapshot", "UiSession", "UiState", "UiAction", "AppIntent",
    "ProofAction", "BubbleAction", "EffectAction", "LayerAction", "ColorAction", "ColorLibraryAction", "FilterPickerAction",
    "HistogramAction", "CustomizationAction", "LayoutSnapshot", "SettingsSnapshot", "BrushSnapshot", "DocumentSnapshot",
    "HostSnapshot", "HistogramSnapshot", "HostState", "WorkspaceHost"];
const SHARED_METRICS: &[&str] = &["PANEL_CONTROL_METRICS", "TILE_SIZE", "TILE_GAP", "TAB_BAR_HEIGHT",
    "PANEL_CONTENT_INSET", "PANEL_EXPANSION_MS", "SURFACE_RADIUS", "UI_TEXT_PT", "BRUSH_SIZE_TILE",
    "BRUSH_SIZE_LABEL_INSET", "BRUSH_SIZE_LABEL_TOP", "RING_TRACK"];
const STYLED_WIDGETS: &[&str] = &["Button", "IconButton", "Checkbox", "ToggleSwitch", "WindowControls",
    "Separator", "SegmentedControl", "AxisSlider", "CompactSlider", "LabeledSlider", "MenuButton",
    "MenuBar", "GripDots", "PillStrip", "TextInput", "TabBar", "Dial", "Scrollbar"];
const KIT_STYLE_RULES: [&str; 3] = ["component reads text input tokens outside the text input catalog",
    "component paints a literal colour", "component paints a literal radius"];
const KIT_STYLE_ALLOWANCE: &[(&str, usize, usize)] = &[
    ("components/bubble.rs", 1, 2), ("components/charts.rs", 0, 2), ("components/charts.rs", 1, 1), ("components/charts.rs", 2, 2),
    ("components/form.rs", 1, 3),
    ("components/layer_row.rs", 0, 1), ("components/layer_row.rs", 2, 4), ("components/number_row.rs", 1, 1),
];
const RETIRED_APP_TYPES: &[&str] = &["DrawCmd", "CustomRenderNode", "CapyTokens", "PanelView",
    "SubtreePaint", "push_scrolled_action_hit", "HitTarget", "EventResponse", "AppMsg", "SetInlineRename",
    "CommitInlineRename", "drawer_key"];

pub(crate) struct Token {
    pub(crate) text: String,
    pub(crate) line: usize,
}

pub(crate) fn tokens(path: &Path, source: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    production_tokens(TokenStream::from_str(source).unwrap_or_else(|e| panic!("{}: {e}", path.display())), &mut tokens);
    tokens
}

fn production_tokens(stream: TokenStream, out: &mut Vec<Token>) {
    let mut iter = stream.into_iter().peekable();
    while let Some(tt) = iter.next() {
        if matches!(&tt, TokenTree::Punct(p) if p.as_char() == '#')
            && let Some(TokenTree::Group(attr)) = iter.peek()
            && attr.delimiter() == Delimiter::Bracket
        {
            let attr = attr.stream().to_string().replace(' ', "");
            if attr.starts_with("doc=") { iter.next(); continue; }
            if attr == "cfg(test)" || attr.starts_with("cfg(all(test,") || attr == "test" {
                iter.next();
                for next in iter.by_ref() {
                    if matches!(next, TokenTree::Group(ref group) if group.delimiter() == Delimiter::Brace)
                        || matches!(next, TokenTree::Punct(ref p) if p.as_char() == ';') { break; }
                }
                continue;
            }
        }
        let line = tt.span().start().line;
        if let TokenTree::Group(group) = tt {
            let (open, close) = match group.delimiter() {
                Delimiter::Brace => ("{", "}"), Delimiter::Parenthesis => ("(", ")"),
                Delimiter::Bracket => ("[", "]"), Delimiter::None => ("", ""),
            };
            out.push(Token { text: open.into(), line });
            production_tokens(group.stream(), out);
            out.push(Token { text: close.into(), line: group.span_close().end().line });
        } else {
            out.push(Token { text: tt.to_string(), line });
        }
    }
}

fn style_value(literal: &str) -> bool {
    if !literal.starts_with(|c: char| c.is_ascii_digit()) { return false; }
    let n = literal.strip_suffix("f32").or_else(|| literal.strip_suffix("f64")).unwrap_or(literal);
    if n == literal && !n.contains(['.', 'e', 'E']) { return false; }
    n.replace('_', "").parse::<f64>().is_ok_and(|v| ![0.0, 0.5, 1.0, 2.0].contains(&v))
}

fn declares_painted_rect(call: &[&str]) -> bool {
    if !call.starts_with(&[".", "declare", "("]) { return false; }
    let mut depth = 0;
    for (i, &word) in call[3..].iter().enumerate() {
        match word {
            ")" if depth == 0 => return true,
            "," if depth == 0 && call.get(i + 4) != Some(&")") => return false,
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
    }
    false
}

fn violations(layer: &str, path: &Path, source: &str) -> Vec<String> {
    let tokens = tokens(path, source);
    let words: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
    let chrome = path.starts_with("widget") || path.starts_with("overlay") || path == Path::new("window_chrome.rs");
    let components = path.starts_with("components");
    let mut errors = Vec::new();
    let (mut policy, mut import_ctk, mut merge_depth) = (false, false, None);
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        let w = token.text.as_str();
        let tail = &words[i..];
        let previous = i.checked_sub(1).map(|p| words[p]);
        let mut report = |msg: &str| errors.push(format!("{}:{}: {msg} ({w})", path.display(), token.line));
        match layer {
            "ctk" => {
                if ["layer_ui", "layer_core", "capy_", "Capy", "Brush", "ZenMode", "zen_mode", "AppIntent", "UiSnapshot",
                    "PanelPart", "WorkspaceHost", "LayerAction", "BubbleAction"].iter().any(|x| w.contains(x))
                    || matches!(w, "EventResponse" | "SubtreePaint" | "SubtreePainter")
                { report("application or retired API in ctk"); }
                if tail.starts_with(&["pub", "fn"]) && words.get(i + 2).is_some_and(|s| s.starts_with("emit_") || s.starts_with("paint_"))
                    && depth == 0 { report("free paint function"); }
                if chrome && (w == "too_many_arguments" || w == "\"Menu\"" || w == "with_alpha"
                    || tail.starts_with(&["Color", "(", "["]) || tail.starts_with(&["Color", ":", ":", "rgba"])) {
                    report("widget embeds application style");
                }
            }
            "layer-ui-kit" => {
                if KIT_MODEL_TYPES.contains(&w) || matches!(w, "layer_ui_app" | "layer_ui_owner" | "layer_host" | "layer_engine") {
                    report("kit takes application state or dispatches application commands");
                }
                if previous == Some("const") && SHARED_METRICS.contains(&w) { report("redeclares a layer_ui metric"); }
                if path == Path::new("theme.rs") && tail.starts_with(&["Color", "(", "["]) {
                    report("derive theme colors from ThemePalette");
                }
                if components && matches!(w, "text_input_fill" | "alert_controls") { report(KIT_STYLE_RULES[0]); }
                if components && (tail.starts_with(&["Color", "(", "["]) || tail.starts_with(&["Color", ":", ":", "rgba"])) {
                    report(KIT_STYLE_RULES[1]);
                }
                let literal_arg = |at: usize| words.get(at).is_some_and(|n| n.contains('.') && n.trim_end_matches("f32").parse::<f64>().is_ok())
                    && words.get(at + 1) == Some(&")");
                if components && (tail.starts_with(&[".", "radius", "("]) && literal_arg(i + 3)
                    || tail.starts_with(&["Radii", ":", ":", "uniform", "("]) && literal_arg(i + 5)) {
                    report(KIT_STYLE_RULES[2]);
                }
                if components && tail.starts_with(&["Interaction", ":", ":", "NONE"])
                    && (path.parent() == Some(Path::new("components")) || i >= 2 && words[i-2..i] == ["state", ":"]) {
                    report("control ignores the mounted interaction");
                }
            }
            "layer-ui-app" => {
                if path == Path::new("lib.rs") && tail.starts_with(&["pub", "mod"]) {
                    report("publish host bindings explicitly and keep their implementation modules private");
                }
                if path == Path::new("lib.rs") && tail.starts_with(&["pub", "use"])
                    && tail[2..].iter().take_while(|word| **word != ";").any(|word|
                        matches!(*word, "ctk" | "layer_ui_kit" | "*" | "PanelPart" | "PanelRegistry" | "PanelModule" | "PanelEventCtx")) {
                    report("the app facade exposes host bindings only");
                }
                if w == "const" { policy = words.get(i+1).is_some_and(|s| s.starts_with("POLICY_")); }
                if w == "use" { import_ctk = words.get(i+1) == Some(&"ctk"); }
                if w == ";" { policy = false; import_ctk = false; }
                if previous == Some("fn") && w == "merge_outcome" { merge_depth = Some(depth); }
                if merge_depth.is_some() && tail.starts_with(&["_", "=", ">"]) { report("wildcard in app intent handler"); }
                if !policy && style_value(w) { report("style literal outside kit"); }
                if RETIRED_APP_TYPES.contains(&w) || w.contains("@fragment") || w.contains("@vertex") || w.contains("fn fs_main")
                    || matches!(w, "with_alpha" | "push_cmd" | "paint_text_styled" | "glass_surface_with_cutout")
                    || tail.starts_with(&["Color", "(", "["]) || tail.starts_with(&["Color", ":", ":", "rgba"])
                    || declares_painted_rect(tail)
                    || tail.starts_with(&["[", "0.0", ",", "0.0", ",", "0.0", ","])
                    || tail.starts_with(&["[", "1.0", ",", "1.0", ",", "1.0", ","])
                { report("drawing or styling belongs in the kit"); }
                if STYLED_WIDGETS.contains(&w) && (import_ctk || {
                    let mut start = i;
                    while start >= 3 && words[start-2..start] == [":", ":"] { start -= 3; }
                    start < i && words[start] == "ctk"
                }) { report("app constructs a raw ctk control"); }
                if (path.starts_with("a11y") || path.starts_with("panels")) && tail.starts_with(&["Rect", ":", ":"])
                    && matches!(words.get(i + 3), Some(&"new" | &"from_min_max")) {
                    report("panel and accessibility bindings must use the mounted layout bounds");
                }
                if tail.starts_with(&["unwrap_or", "("]) && words.get(i+2).is_some_and(|s| s.starts_with('"') && s.chars().any(char::is_alphabetic)) {
                    report("English fallback text belongs in localization");
                }
            }
            _ => unreachable!(),
        }
        if w == "{" { depth += 1; }
        if w == "}" {
            depth -= 1;
            if merge_depth == Some(depth) { merge_depth = None; }
        }
    }
    errors
}

pub(crate) fn sources(src: &Path) -> Vec<(PathBuf, String)> {
    let mut dirs = vec![src.to_owned()];
    let mut files = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { dirs.push(path); }
            else if path.extension().is_some_and(|e| e == "rs") && !path.to_string_lossy().ends_with("tests.rs") {
                let source = fs::read_to_string(&path).unwrap();
                files.push((path.strip_prefix(src).unwrap().to_owned(), source));
            }
        }
    }
    files
}

pub fn scan() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let layer = env!("CARGO_PKG_NAME");
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let forbidden: &[&str] = match layer {
        "ctk" => &["layer-"],
        "layer-ui-kit" => &["layer-ui-app", "layer-workspace", "layer-engine", "layer-host", "layer-ui-owner"],
        _ => &[],
    };
    for dep in forbidden { assert!(!manifest.contains(dep), "{layer} may not depend on {dep}"); }
    let mut errors: Vec<_> = sources(&root.join("src")).iter().flat_map(|(path, source)| violations(layer, path, source)).collect();
    if layer == "layer-ui-kit" { errors = kit_style_allowance(errors); }
    errors.sort();
    assert!(errors.is_empty(), "{layer} boundary violations:\n{}", errors.join("\n"));
}

fn kit_style_allowance(errors: Vec<String>) -> Vec<String> {
    let (style, mut other): (Vec<_>, Vec<_>) = errors.into_iter().partition(|e| KIT_STYLE_RULES.iter().any(|rule| e.contains(rule)));
    let mut found = std::collections::BTreeMap::<(String, usize), usize>::new();
    for error in &style {
        let rule = KIT_STYLE_RULES.iter().position(|rule| error.contains(rule)).unwrap();
        *found.entry((error.split(':').next().unwrap().to_owned(), rule)).or_default() += 1;
    }
    for &(path, rule, allowed) in KIT_STYLE_ALLOWANCE {
        if found.get(&(path.to_owned(), rule)).copied().unwrap_or(0) < allowed {
            other.push(format!("{path}: shrink the allowance for \"{}\" to the {} sites left", KIT_STYLE_RULES[rule], found.get(&(path.to_owned(), rule)).copied().unwrap_or(0)));
        }
    }
    other.extend(style.into_iter().filter(|error| {
        let path = error.split(':').next().unwrap();
        let rule = KIT_STYLE_RULES.iter().position(|rule| error.contains(rule)).unwrap();
        let allowed = KIT_STYLE_ALLOWANCE.iter().find(|entry| entry.0 == path && entry.1 == rule).map_or(0, |entry| entry.2);
        found[&(path.to_owned(), rule)] > allowed
    }));
    other
}

#[test]
fn kit_components_read_style_tokens_only() {
    let component = Path::new("components/chip.rs");
    let source = "fn paint() { ctx.declare(r).radius(4.0).fill(c.text_input_fill).finish(); ctx.declare(r).radii(Radii::uniform(2.0)).fill(Color::rgba(0.1, 0.1, 0.1, 1.0)).finish(); }";
    let errors = violations("layer-ui-kit", component, source);
    for (rule, count) in KIT_STYLE_RULES.iter().zip([1, 1, 2]) {
        assert_eq!(errors.iter().filter(|error| error.contains(rule)).count(), count, "{errors:?}");
    }
    assert!(violations("layer-ui-kit", component, "fn paint() { ctx.declare(r).radius(m.radius.control).fill(style.fill).finish(); }").is_empty());
    assert!(violations("layer-ui-kit", Path::new("theme.rs"), source).iter().all(|error| !KIT_STYLE_RULES.iter().any(|rule| error.contains(rule))));
    let over = kit_style_allowance(violations("layer-ui-kit", component, source));
    assert_eq!(over.iter().filter(|error| error.starts_with("components/chip.rs:")).count(), 4, "{over:?}");
    assert!(over.iter().any(|error| error.starts_with("components/layer_row.rs: shrink")), "{over:?}");
}

#[test]
fn production_after_test_items_and_multiline_controls_are_checked() {
    let path = Path::new("components/nested/control.rs");
    let prod = "#[cfg(test)] mod local { fn example() { let _ = UiSession; } }
                #[cfg(all(test, not(target_os=\"windows\")))] fn fixture() { let _ = UiAction; }
                fn paint(model: &UiSnapshot) { let _ = \"UiAction\"; }";
    let errors = violations("layer-ui-kit", path, prod);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("UiSnapshot"));
    assert_eq!(violations("layer-ui-kit", path, "fn filter(doc: &DocumentSnapshot){ EffectAction::CancelFilter; }").len(), 2);
    assert_eq!(violations("ctk", path, "struct Button; #[cfg(test)] mod stub { struct Brush; } struct BrushMode;").len(), 1);
    assert_eq!(violations("layer-ui-app", path, "use ctk::{Checkbox as Check}; fn colors(){ let _ = Color(\n[0.;4]); let _ = 24_f32 + 5.; }").len(), 4);
    assert!(violations("layer-ui-app", path, "fn f(){ let _ = (v.2, 2.0, 0.5, 1e0, 1_u32, \"12.3\"); }").is_empty());
    let draw = "fn f(){let paint = &mut ctx.paint; paint.declare(cell.translate(1.0, 0.0),).finish();ctx.declare(None, id, || make_node());}";
    assert_eq!(violations("layer-ui-app", path, draw).len(), 1);
    assert_eq!(violations("layer-ui-app", Path::new("panels/future.rs"), "fn card(){ Rect::new(rect.x, row.y, w, h); }").len(), 1);
    assert_eq!(violations("layer-ui-app", Path::new("a11y/panels.rs"), "fn collect(){Rect::new(x,y,w,h);}").len(), 1);
}

#[test]
fn app_facade_keeps_registration_and_kit_implementation_private() {
    let path = Path::new("lib.rs");
    let leaked = "pub mod panels; pub use ctk::{self as mechanism}; pub use layer_ui_kit::theme::CapyTheme;
        pub use panels::{PanelRegistry as Registry, PanelPart}; pub use host::*;";
    assert_eq!(violations("layer-ui-app", path, leaked).len(), 5);
    let bindings = "mod panels; pub(crate) use ctk::LocalHit; pub use host::{WorkspaceHost, BuiltScene};";
    assert!(violations("layer-ui-app", path, bindings).is_empty());
}
