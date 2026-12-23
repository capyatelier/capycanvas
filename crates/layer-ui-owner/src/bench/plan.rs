use super::gesture::GestureKind;
use serde_json::Value;

const SCHEMA: &str = "capy-brush-bench-plan/0";
pub const MAX_GESTURE_MS: u32 = 30_000;
const DEFAULT_COLOR: [f32; 4] = [0.08, 0.09, 0.12, 1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Blank,
    Photo,
    Working,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSpec {
    pub kind: DocumentKind,
    pub size: [u32; 2],
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    Fit,
    Scale(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunSpec {
    pub name: String,
    pub brush_id: u32,
    pub brush_name: Option<String>,
    pub size_px: Option<f32>,
    pub fit_size_px: Option<f32>,
    pub gesture: GestureKind,
    pub zoom: Zoom,
    pub repeats: u32,
    pub duration_ms: u32,
    pub color: [f32; 4],
    pub detail: bool,
    pub profile: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub name: String,
    pub run_id: Option<String>,
    pub document: DocumentSpec,
    pub runs: Vec<RunSpec>,
    pub sha256: String,
    pub source: Value,
}

pub fn parse_plan(text: &str) -> Result<Plan, String> {
    let source: Value = serde_json::from_str(text).map_err(|error| format!("plan is not JSON: {error}"))?;
    if let Some(schema) = source.get("schema").and_then(Value::as_str) && schema != SCHEMA {
        return Err(format!("plan schema {schema} is not {SCHEMA}"));
    }
    let name = text_field(&source, "name")?;
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        return Err(format!("plan name {name:?} cannot name a folder"));
    }
    let run_id = source.get("run_id").map(|value| value.as_str().map(str::to_owned).ok_or("run_id must be text")).transpose()?;
    if run_id.as_deref().is_some_and(|id| id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.')) {
        return Err("run_id cannot name a folder".into());
    }
    let document = parse_document(source.get("document").ok_or("plan has no document")?)?;
    let (detail, profile) = (flag(&source, "detail", true)?, flag(&source, "profile", false)?);
    let runs = source
        .get("runs")
        .and_then(Value::as_array)
        .ok_or("plan has no runs")?
        .iter()
        .enumerate()
        .map(|(index, run)| parse_run(run, detail, profile).map_err(|error| format!("run {index}: {error}")))
        .collect::<Result<Vec<_>, _>>()?;
    if runs.is_empty() {
        return Err("plan has no runs".into());
    }
    Ok(Plan { name, run_id, document, runs, sha256: layer_ui::paper_library::sha256_hex(text.as_bytes()), source })
}

fn flag(value: &Value, key: &str, default: bool) -> Result<bool, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(flag) => flag.as_bool().ok_or_else(|| format!("{key} must be true or false")),
    }
}

fn text_field(value: &Value, key: &str) -> Result<String, String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("{key} must be text"))
}

fn positive(value: &Value, key: &str) -> Result<Option<f64>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(number) => match number.as_f64() {
            Some(n) if n.is_finite() && n > 0.0 => Ok(Some(n)),
            _ => Err(format!("{key} must be a positive number")),
        },
    }
}

fn whole(value: &Value, key: &str) -> Result<Option<u32>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(number) => number.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0).map(Some).ok_or_else(|| format!("{key} must be a positive whole number")),
    }
}

fn parse_document(value: &Value) -> Result<DocumentSpec, String> {
    let kind = match text_field(value, "kind")?.as_str() {
        "blank" => DocumentKind::Blank,
        "photo" => DocumentKind::Photo,
        "working" => DocumentKind::Working,
        other => return Err(format!("document kind {other:?} is not blank, photo or working")),
    };
    let size = [whole(value, "w")?.ok_or("document has no w")?, whole(value, "h")?.ok_or("document has no h")?];
    let path = value.get("path").and_then(Value::as_str).map(str::to_owned);
    if kind != DocumentKind::Blank && path.as_deref().is_none_or(str::is_empty) {
        return Err("a photo or working document needs a path".into());
    }
    Ok(DocumentSpec { kind, size, path })
}

fn parse_run(value: &Value, detail: bool, profile: bool) -> Result<RunSpec, String> {
    let name = text_field(value, "run")?;
    let brush_id = value.get("brush_id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).ok_or("brush_id must be a whole number")?;
    let gesture_name = text_field(value, "gesture")?;
    let gesture = GestureKind::from_name(&gesture_name).ok_or_else(|| format!("unknown gesture {gesture_name:?}"))?;
    let zoom = match value.get("zoom") {
        None => Zoom::Fit,
        Some(Value::String(text)) if text == "fit" => Zoom::Fit,
        Some(number) => match number.as_f64() {
            Some(z) if z.is_finite() && z > 0.0 => Zoom::Scale(z as f32),
            _ => return Err("zoom must be \"fit\" or a positive number".into()),
        },
    };
    let duration_ms = whole(value, "duration_ms")?.unwrap_or_else(|| gesture.default_duration_ms());
    if duration_ms > MAX_GESTURE_MS {
        return Err(format!("duration_ms {duration_ms} is over {MAX_GESTURE_MS}; use repeats for sustained runs"));
    }
    if duration_ms < gesture.min_duration_ms() {
        return Err(format!("duration_ms {duration_ms} is under the {} ms that {} needs", gesture.min_duration_ms(), gesture.name()));
    }
    let color = match value.get("color") {
        None | Some(Value::Null) => DEFAULT_COLOR,
        Some(color) => color
            .as_array()
            .filter(|channels| channels.len() == 4)
            .and_then(|channels| {
                let mut rgba = [0.0; 4];
                for (slot, channel) in rgba.iter_mut().zip(channels) {
                    *slot = channel.as_f64().filter(|c| (0.0..=1.0).contains(c))? as f32;
                }
                Some(rgba)
            })
            .ok_or("color must be four numbers from 0 to 1")?,
    };
    let profile = flag(value, "profile", profile)?;
    let detail = flag(value, "detail", detail)? || profile;
    Ok(RunSpec {
        name,
        brush_id,
        brush_name: value.get("brush_name").and_then(Value::as_str).map(str::to_owned),
        size_px: positive(value, "size_px")?.map(|size| size as f32),
        fit_size_px: positive(value, "fit_size_px")?.map(|size| size as f32),
        gesture,
        zoom,
        repeats: whole(value, "repeats")?.unwrap_or(1),
        duration_ms,
        color,
        detail,
        profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOL_EXAMPLE: &str = r#"{
      "schema": "capy-brush-bench-plan/0", "name": "tcl-screen", "kind": "screen", "device": "tcl", "platform": "android",
      "tier": "low", "refresh_hz": 60, "target_hz": 60,
      "document": {"kind": "photo", "w": 4248, "h": 2832, "path": "capy-tier-12mp.jpg"},
      "runs": [
        {"run": "2-default-block-in-fit", "brush_id": 2, "brush_name": "Pencil", "size_px": null, "gesture": "block-in",
         "zoom": "fit", "repeats": 3, "duration_ms": 6000, "rate_row": true},
        {"run": "2-300-hatching-1x", "brush_id": 2, "size_px": 300, "fit_size_px": 512, "gesture": "hatching", "zoom": 1.0, "profile": true}
      ]
    }"#;

    #[test]
    fn the_host_plan_parses_with_defaults_and_echoes_its_source() {
        let plan = parse_plan(SOL_EXAMPLE).unwrap();
        assert_eq!(plan.name, "tcl-screen");
        assert_eq!(plan.run_id, None);
        assert_eq!(plan.document, DocumentSpec { kind: DocumentKind::Photo, size: [4248, 2832], path: Some("capy-tier-12mp.jpg".into()) });
        assert_eq!(plan.runs[0], RunSpec {
            name: "2-default-block-in-fit".into(), brush_id: 2, brush_name: Some("Pencil".into()), size_px: None, fit_size_px: None, gesture: GestureKind::BlockIn,
            zoom: Zoom::Fit, repeats: 3, duration_ms: 6000, color: DEFAULT_COLOR, detail: true, profile: false,
        });
        let second = &plan.runs[1];
        assert_eq!((second.size_px, second.fit_size_px, second.zoom, second.repeats, second.detail, second.profile), (Some(300.0), Some(512.0), Zoom::Scale(1.0), 1, true, true));
        assert_eq!(second.duration_ms, GestureKind::Hatching.default_duration_ms());
        assert_eq!(plan.source["tier"], "low");
        assert_eq!(plan.sha256.len(), 64);
        assert_eq!(plan.sha256, parse_plan(SOL_EXAMPLE).unwrap().sha256);
    }

    #[test]
    fn each_run_takes_the_plan_detail_and_profile_unless_it_sets_its_own() {
        let plan = parse_plan(r#"{"name":"p","detail":false,"profile":true,"document":{"kind":"blank","w":64,"h":64},"runs":[
            {"run":"a","brush_id":1,"gesture":"flicks"},{"run":"b","brush_id":1,"gesture":"flicks","profile":false},
            {"run":"c","brush_id":1,"gesture":"flicks","profile":false,"detail":true}]}"#).unwrap();
        assert_eq!(plan.runs.iter().map(|run| (run.detail, run.profile)).collect::<Vec<_>>(), [(true, true), (false, false), (true, false)]);
    }

    #[test]
    fn plans_the_runner_cannot_follow_are_refused_with_the_reason() {
        let run = |extra: &str| format!(r#"{{"name":"p","document":{{"kind":"blank","w":64,"h":64}},"runs":[{{"run":"r","brush_id":1,"gesture":"block-in"{extra}}}]}}"#);
        assert!(parse_plan(&run("")).is_ok());
        for (extra, reason) in [
            (r#","duration_ms":600000"#, "use repeats"),
            (r#","gesture":"rework","duration_ms":1200"#, "rework needs"),
            (r#","gesture":"circles""#, "unknown gesture"),
            (r#","zoom":"wide""#, "zoom must be"),
            (r#","size_px":-4"#, "size_px must be"),
            (r#","color":[1,0,0]"#, "color must be"),
            (r#","repeats":0"#, "repeats must be"),
            (r#","profile":"gpu""#, "profile must be"),
        ] {
            let error = parse_plan(&run(extra)).unwrap_err();
            assert!(error.contains(reason), "{extra}: {error}");
        }
        for (plan, reason) in [
            (r#"{"name":"p","document":{"kind":"photo","w":64,"h":64},"runs":[{"run":"r","brush_id":1,"gesture":"flicks"}]}"#, "needs a path"),
            (r#"{"name":"../p","document":{"kind":"blank","w":64,"h":64},"runs":[{"run":"r","brush_id":1,"gesture":"flicks"}]}"#, "cannot name a folder"),
            (r#"{"name":"p","document":{"kind":"blank","w":64,"h":64},"runs":[]}"#, "no runs"),
            (r#"{"schema":"capy-brush-bench-plan/9","name":"p"}"#, "schema"),
            ("not json", "not JSON"),
        ] {
            let error = parse_plan(plan).unwrap_err();
            assert!(error.contains(reason), "{plan}: {error}");
        }
    }
}
