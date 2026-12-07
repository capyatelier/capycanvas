pub(super) struct Rule {
    pub index: usize,
    pub hash: u64,
    pub selector: String,
}

const STYLESHEET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/layer-linux/src/style.css");

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find("*/").map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out
}

pub(crate) fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

fn block_end(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, ch) in text[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 { return open + i; }
            }
            _ => {}
        }
    }
    text.len()
}

fn collect(text: &str, context: &str, out: &mut Vec<(String, String)>) {
    let mut rest = text.trim();
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].split_whitespace().collect::<Vec<_>>().join(" ");
        let close = block_end(rest, open);
        let body = &rest[open + 1..close];
        if selector.starts_with("@media") {
            collect(body, &selector, out);
        } else {
            let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push((if context.is_empty() { selector } else { format!("{context} {selector}") }, body));
        }
        rest = rest[(close + 1).min(rest.len())..].trim();
    }
}

pub(super) fn load() -> Vec<Rule> {
    let text = strip_comments(&std::fs::read_to_string(STYLESHEET).unwrap());
    let mut blocks = Vec::new();
    collect(&text, "", &mut blocks);
    blocks.into_iter().enumerate().map(|(index, (selector, body))| Rule {
        index,
        hash: fnv(&format!("{selector} {{ {body} }}")),
        selector,
    }).collect()
}

const GTK_SOURCES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/layer-linux/src");

fn production_sources() -> Vec<String> {
    let mut stack = vec![std::path::PathBuf::from(GTK_SOURCES)];
    let mut files = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" { stack.push(path); }
            } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
                files.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    files
}

fn quoted(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('"') {
        let Some(len) = rest[open + 1..].find('"') else { break };
        found.push(&rest[open + 1..open + 1 + len]);
        rest = &rest[open + len + 2..];
    }
    found
}

pub(super) fn classes() -> std::collections::BTreeSet<String> {
    const CALLS: [&str; 6] = ["add_css_class(", "remove_css_class(", "set_css_classes(", "css_classes(", "has_css_class(", "toggle_css_class("];
    let mut found = std::collections::BTreeSet::new();
    for text in production_sources() {
        for call in CALLS {
            let mut rest = text.as_str();
            while let Some(at) = rest.find(call) {
                let body = &rest[at + call.len()..];
                let mut depth = 1usize;
                let end = body.char_indices().find(|&(_, ch)| {
                    match ch { '(' => depth += 1, ')' => depth -= 1, _ => {} }
                    depth == 0
                }).map_or(body.len(), |(i, _)| i);
                for literal in quoted(&body[..end]) {
                    if literal.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic()) && literal.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
                        found.insert(literal.to_owned());
                    }
                }
                rest = body;
            }
        }
    }
    found
}

pub(super) fn widgets() -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    for text in production_sources() {
        for prefix in ["gtk::", "adw::"] {
            for (at, _) in text.match_indices(prefix) {
                let before = text[..at].chars().next_back();
                if before.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') { continue; }
                let name: String = text[at + prefix.len()..].chars().take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_').collect();
                if name.chars().next().is_some_and(|ch| ch.is_ascii_uppercase()) {
                    found.insert(format!("{prefix}{name}"));
                }
            }
        }
    }
    found
}

const PAINT_MARKERS: [&str; 12] = ["set_alpha(", "RGBA::new(", "RGBA::BLACK", "RGBA::WHITE", "ColorNode::new", "add_color_stop", "set_line_width", "rounded_rect", "RoundedRect::new", ".set_source_rgba", "cairo::", "set_corner_radius"];

pub(crate) fn production_files() -> Vec<(String, String)> {
    let mut stack = vec![std::path::PathBuf::from(GTK_SOURCES)];
    let mut files = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" { stack.push(path); }
            } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
                let relative = path.strip_prefix(GTK_SOURCES).unwrap().to_string_lossy().into_owned();
                files.push((relative, std::fs::read_to_string(path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

pub(crate) fn production_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut previous = "";
    for line in text.lines() {
        if previous == "#[cfg(test)]" && line.starts_with("mod ") {
            lines.pop();
            break;
        }
        lines.push(line.trim());
        previous = line;
    }
    lines
}

fn painted_lines() -> Vec<(String, String)> {
    let mut sites = Vec::new();
    for (file, text) in production_files() {
        let mut seen = std::collections::BTreeMap::<u64, usize>::new();
        for line in production_lines(&text).into_iter().filter(|line| PAINT_MARKERS.iter().any(|marker| line.contains(marker))) {
            let hash = fnv(line);
            let count = seen.entry(hash).or_default();
            sites.push((format!("{file}\t{hash:016x}\t{count}"), line.to_owned()));
            *count += 1;
        }
    }
    sites
}

pub(super) fn painted_sites() -> Vec<String> {
    painted_lines().into_iter().map(|(site, _)| site).collect()
}
