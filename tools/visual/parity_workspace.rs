use super::{Event, Rect, center, click};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

pub fn workspace() -> (&'static str, &'static str) {
    match std::env::var("CAPY_PARITY_WORKSPACE")
        .as_deref()
        .unwrap_or("paint")
    {
        "paint" => ("paint", "builtin:workspace:illustrator"),
        "sketch" => ("sketch", "builtin:workspace:painter"),
        "photo" => ("photo", "builtin:workspace:photographer"),
        name => panic!("unknown drawing workspace {name}"),
    }
}

pub fn panel_id(name: &str) -> String {
    if let Some(id) = name
        .strip_prefix("CustomToolbar(")
        .and_then(|v| v.strip_suffix(')'))
    {
        return format!("custom-toolbar-{id}");
    }
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

pub fn drawing_state(state: &str) -> bool {
    let (name, _) = workspace();
    state
        .strip_prefix(name)
        .is_some_and(|remainder| remainder.starts_with('-'))
}

pub fn bounds(value: &Value) -> Option<Rect> {
    let r: Rect = serde_json::from_value(value.clone()).ok()?;
    (r.iter().all(|n| n.is_finite()) && r[2] > 0.0 && r[3] > 0.0).then_some(r)
}

pub fn visible(view: &Value) -> BTreeSet<String> {
    ["tabs", "rails", "panels"]
        .into_iter()
        .flat_map(|key| {
            view[key]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .map(|k| panel_id(k))
        })
        .collect()
}

pub fn panel_rect(view: &Value, panel: &str) -> Option<Rect> {
    view["panels"].as_object()?.iter().find_map(|(name, data)| {
        (panel_id(name) == panel)
            .then(|| bounds(&data["rect"]))
            .flatten()
    })
}

fn wait_view(mut read: impl FnMut() -> Value, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let v = read();
        if ready(&v) || Instant::now() >= deadline {
            return v;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub fn switch(
    read: impl FnMut() -> Value,
    button: Option<Rect>,
    perform: &mut impl FnMut(&[Event]),
) -> Value {
    let (_, id) = workspace();
    if let Some(rect) = button {
        click(perform, center(rect));
    }
    wait_view(read, |v| v["workspace_id"] == id && !visible(v).is_empty())
}

pub fn expand(states: Vec<String>, view: &Value) -> Vec<String> {
    let (workspace, _) = workspace();
    states
        .into_iter()
        .flat_map(|s| {
            if s == format!("{workspace}-panels") {
                visible(view)
                    .into_iter()
                    .map(|p| format!("{workspace}-panel-{p}"))
                    .collect()
            } else {
                vec![s]
            }
        })
        .collect()
}

pub fn activate(panel: &str, mut read: impl FnMut() -> Value, perform: &mut impl FnMut(&[Event])) {
    let current = read();
    let lookup = |kind: &str| {
        current[kind]
            .as_object()?
            .iter()
            .find_map(|(p, r)| (panel_id(p) == panel).then(|| bounds(r)).flatten())
    };
    if let Some(rect) = lookup("tabs").or_else(|| {
        panel_rect(&current, panel)
            .is_none()
            .then(|| lookup("rails"))
            .flatten()
    }) {
        click(perform, center(rect));
    }
    wait_view(read, |v| panel_rect(v, panel).is_some());
}

pub fn metadata(meta: &mut Value, view: &Value, state: &str, accessibility: &Path) {
    let (name, id) = workspace();
    meta["workspace_id"] = view["workspace_id"].clone();
    if state != format!("{name}-default") && !state.starts_with(&format!("{name}-panel-")) {
        return;
    }
    let accessible: Option<Value> = std::fs::read(accessibility)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let selected: Vec<&str> = accessible
        .as_ref()
        .and_then(|a| a["nodes"].as_array())
        .into_iter()
        .flatten()
        .filter(|node| {
            node["role"] == "toggle button"
                && node["states"].as_array().is_some_and(|flags| {
                    ["visible", "showing", "pressed"]
                        .iter()
                        .all(|s| flags.iter().any(|flag| flag == *s))
                })
        })
        .filter_map(|node| {
            if let Some(id) = node["id"]
                .as_str()
                .and_then(|s| s.strip_prefix("workspace-switch-"))
            {
                return Some(id);
            }
            match node["description"].as_str()? {
                "Switch to Paint workspace" => Some("builtin:workspace:illustrator"),
                "Switch to Sketch workspace" => Some("builtin:workspace:painter"),
                "Switch to Photo workspace" => Some("builtin:workspace:photographer"),
                _ => None,
            }
        })
        .collect();
    let presented = match selected.as_slice() {
        [id] => Some(*id),
        _ => None,
    };
    meta["presented_workspace_id"] = json!(presented);
    meta["visible_tabs"] = json!(visible(view));
    meta["workspace"] = json!(name);
    let requested = state.strip_prefix(&format!("{name}-panel-"));
    let rect = requested.and_then(|panel| panel_rect(view, panel));
    meta["active_panel"] = json!(requested.filter(|_| rect.is_some()));
    meta["target_rect"] = json!(rect);
    if presented != Some(id)
        || view["workspace_id"] != id
        || visible(view).is_empty()
        || requested.is_some() && rect.is_none()
    {
        meta["status"] = json!("skipped");
        meta["step"] = json!("requested workspace or panel absent in presented layout");
    }
}

#[test]
fn matrix_collects_tab_rail_and_singleton_and_rejects_an_inactive_tab() {
    let view = json!({"workspace_id":"builtin:workspace:illustrator","tabs":{"ToolSettings":[5,8,60,32]},"rails":{"Layers":[9,20,32,32]},"panels":{"CustomToolbar(2)":{"rect":[1,2,38,300]},"Layers":{"rect":[44,50,200,250]}}});
    assert_eq!(
        visible(&view).into_iter().collect::<Vec<_>>(),
        ["custom-toolbar-2", "layers", "tool-settings"]
    );
    assert_eq!(panel_rect(&view, "tool-settings"), None);
    assert_eq!(panel_rect(&view, "layers"), Some([44., 50., 200., 250.]));
}
