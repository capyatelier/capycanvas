use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PRODUCTION_CRATES: [&str; 5] = [
    "crates/layer-ui", "crates/layer-ui-app", "crates/layer-ui-owner", "crates/layer-workspace", "crates/layer-host",
];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" && name != "examples" { sources(&path, out); }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") && !name.ends_with("_test.rs") {
            out.push(path);
        }
    }
}

fn matching_brace(text: &str, open: usize) -> usize {
    let bytes = text.as_bytes();
    let (mut depth, mut index) = (0_usize, open);
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' { index += if bytes[index] == b'\\' { 2 } else { 1 }; }
            }
            b'\'' if bytes.get(index + 2) == Some(&b'\'') || bytes.get(index + 3) == Some(&b'\'') => index += 2,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 { return index; }
            }
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

fn production_text(path: &Path) -> String {
    let mut text = std::fs::read_to_string(path).unwrap();
    while let Some(start) = text.match_indices("#[cfg(test)]").map(|(at, _)| at).find(|at| {
        let item = text[*at + "#[cfg(test)]".len()..].trim_start();
        let item = item.trim_start_matches(|c: char| c != 'm' && c != '\n' && c != ';');
        item.starts_with("mod ") && item.find(['{', ';']).is_some_and(|end| item.as_bytes()[end] == b'{')
    }) {
        let open = start + text[start..].find('{').unwrap();
        let close = matching_brace(&text, open);
        text.replace_range(start..=close.min(text.len() - 1), "");
    }
    text
}

fn change_returning_methods() -> BTreeSet<String> {
    let mut files = Vec::new();
    sources(&workspace().join("crates/layer-ui/src"), &mut files);
    let mut names = BTreeSet::new();
    for file in files {
        let text = production_text(&file);
        for (index, _) in text.match_indices("fn ") {
            let rest = &text[index + 3..];
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let signature_end = rest.find(['{', ';']).unwrap_or(rest.len());
            let signature = &rest[..signature_end];
            let public = text[..index].split_whitespace().next_back().is_some_and(|visibility| visibility.starts_with("pub"));
            if !public || !signature.contains("&mut self") { continue; }
            let Some(arrow) = signature.rfind("->") else { continue };
            let returns = &signature[arrow..];
            if !name.is_empty() && (returns.contains("UiChange") || returns.contains("InputReply")) { names.insert(name); }
        }
    }
    names
}

fn discarded_statements(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (index, _) in text.match_indices("let") {
        let after = text[index + 3..].trim_start();
        let Some(after) = after.strip_prefix('_') else { continue };
        let Some(expression) = after.trim_start().strip_prefix('=') else { continue };
        if expression.starts_with('=') { continue; }
        let end = expression.find(';').unwrap_or(expression.len());
        found.push(expression[..end].to_owned());
    }
    found
}

fn calls(expression: &str, name: &str) -> bool {
    expression.match_indices(name).any(|(at, _)| {
        let before = expression[..at].chars().next_back();
        let after = &expression[at + name.len()..];
        after.starts_with('(') && !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[test]
fn production_code_never_discards_a_session_change_with_let_underscore() {
    let methods = change_returning_methods();
    assert!(methods.contains("dispatch") && methods.contains("set_workspace_access") && methods.contains("reset_document_close"));
    let mut violations = Vec::new();
    for krate in PRODUCTION_CRATES {
        let mut files = Vec::new();
        sources(&workspace().join(krate).join("src"), &mut files);
        for file in files {
            for expression in discarded_statements(&production_text(&file)) {
                if !expression.contains('|') && methods.iter().any(|name| calls(&expression, name)) {
                    violations.push(format!("{}: let _ ={}", file.strip_prefix(workspace()).unwrap().display(), expression.split_whitespace().collect::<Vec<_>>().join(" ")));
                }
            }
        }
    }
    assert!(violations.is_empty(), "merge the change into what is published or defer_publication it:\n{}", violations.join("\n"));
}

#[test]
fn the_guard_recognises_a_discarded_change() {
    let sample = "fn f() { let _ = session.set_workspace_access(a); let _unused = 1; let x = session.dispatch(a); }";
    let found = discarded_statements(sample);
    assert_eq!(found.len(), 1);
    assert!(calls(&found[0], "set_workspace_access"));
    assert!(!calls("self.dispatch_with(a)", "dispatch"));
}

fn strip_comments_and_strings(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1usize;
                while i + 1 < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes[i + 1] == b'*' { depth += 1; i += 2; }
                    else if bytes[i] == b'*' && bytes[i + 1] == b'/' { depth -= 1; i += 2; }
                    else { i += 1; }
                }
            }
            b'"' => {
                out.push(' ');
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' { i += if bytes[i] == b'\\' { 2 } else { 1 }; }
                if i < bytes.len() { i += 1; }
            }
            b'\'' if bytes.get(i + 2) == Some(&b'\'') || (bytes.get(i + 1) == Some(&b'\\') && bytes.get(i + 3) == Some(&b'\'')) => {
                out.push(' ');
                i += if bytes.get(i + 1) == Some(&b'\\') { 4 } else { 3 };
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn count_preview_calls(text: &str) -> usize {
    let code = strip_comments_and_strings(text);
    const WRAPPERS: [&str; 3] = ["preview_edit", "preview_reserved_edit", "cancel_preview_edit"];
    const DIRECT: [&str; 6] = [
        "editor.preview", "editor.preview_reserved", "editor.cancel_preview",
        "Editor::preview", "Editor::preview_reserved", "Editor::cancel_preview",
    ];
    let mut total = 0;
    for name in WRAPPERS {
        for (at, _) in code.match_indices(name) {
            let before = &code[..at];
            let after = code[at + name.len()..].trim_start();
            if !after.starts_with('(') { continue; }
            if before.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') { continue; }
            if before.trim_end().ends_with("fn") && before.trim_end().strip_suffix("fn").is_none_or(|p| !p.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')) {
                continue;
            }
            total += 1;
        }
    }
    for name in DIRECT {
        for (at, _) in code.match_indices(name) {
            let before = &code[..at];
            let after = code[at + name.len()..].trim_start();
            if !after.starts_with('(') { continue; }
            if before.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') { continue; }
            total += 1;
        }
    }
    total
}

#[test]
fn preview_document_writes_come_only_from_registered_draft_owners() {
    let expected: std::collections::BTreeMap<&str, usize> = [
        ("crates/layer-engine/src/canvas.rs", 3),
        ("crates/layer-ui/src/art_layers.rs", 6),
        ("crates/layer-ui/src/document_color_edit.rs", 2),
        ("crates/layer-ui/src/effects.rs", 4),
        ("crates/layer-ui/src/fill_gesture.rs", 5),
        ("crates/layer-ui/src/object_editing.rs", 12),
        ("crates/layer-ui/src/object_motion.rs", 3),
        ("crates/layer-ui/src/operation.rs", 1),
        ("crates/layer-ui/src/operation/placement.rs", 1),
        ("crates/layer-ui/src/selection_properties.rs", 1),
        ("crates/layer-ui/src/text_balloon.rs", 5),
        ("crates/layer-ui/src/text_balloon_properties.rs", 1),
        ("crates/layer-ui/src/text_canvas.rs", 1),
        ("crates/layer-ui/src/text_layout_queue.rs", 5),
        ("crates/layer-ui/src/text_properties.rs", 1),
        ("crates/layer-ui/src/vector_lines.rs", 3),
        ("crates/layer-ui/src/vector_moves.rs", 8),
        ("crates/layer-ui/src/vector_points.rs", 1),
    ].into_iter().collect();
    let root = workspace();
    let mut found = std::collections::BTreeMap::new();
    for top in ["crates", "apps"] {
        let dir = root.join(top);
        if !dir.is_dir() { continue; }
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let src = entry.path().join("src");
            if !src.is_dir() { continue; }
            let mut files = Vec::new();
            sources(&src, &mut files);
            for file in files {
                let count = count_preview_calls(&production_text(&file));
                if count > 0 {
                    let rel = file.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                    found.insert(rel, count);
                }
            }
        }
    }
    let expected_owned: std::collections::BTreeMap<String, usize> = expected.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    assert_eq!(found, expected_owned, "unregistered or changed preview write caller; register its ActiveDraft owner or use a named lasting write");
}

#[test]
fn the_preview_guard_rejects_unregistered_wrappers_and_direct_editor_previews() {
    assert_eq!(count_preview_calls("fn preview_edit(&mut self) {} fn f() { self.engine.restore_working(w); }"), 0);
    assert_eq!(count_preview_calls("fn f() { self.engine.preview_edit(e)?; }"), 1);
    assert_eq!(count_preview_calls("fn f() { self.engine.preview_reserved_edit(e, r)?; self.engine.cancel_preview_edit(inv)?; }"), 2);
    assert_eq!(count_preview_calls("fn f() { self.editor.preview(e)?; Editor::cancel_preview(&mut ed, inv)?; }"), 2);
    assert_eq!(count_preview_calls("// self.engine.preview_edit(e)\nlet s = \"self.engine.preview_edit(e)\";"), 0);
}
