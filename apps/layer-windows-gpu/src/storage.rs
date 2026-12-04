use layer_host::StorageRoots;
use layer_windows_common::storage::Storage;
use layer_ui::Settings;
use layer_ui_owner::LaunchProbeInfo;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const DEFAULT_FOLDER: &str = "CapyCanvas-Gpu-Dev";

pub fn load_saved_settings_from(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take((Settings::MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > Settings::MAX_FILE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub fn latency_trace_enabled() -> bool {
    std::env::var("CAPY_LATENCY_TRACE").ok().is_some_and(|value| {
        let trimmed = value.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    })
}

pub fn probe_file_name(process_id: u32, window_id: u64) -> String {
    let resolved_window = if window_id == 0 { 1 } else { window_id };
    format!("presentation-probe-{process_id}-{resolved_window}.json")
}

pub fn latency_trace_prefix(process_id: u32, window_id: u64) -> String {
    let resolved_window = if window_id == 0 { 1 } else { window_id };
    format!("latency-{process_id}-{resolved_window}")
}

pub fn format_probe_json(probe: &LaunchProbeInfo, window_id: u64) -> Result<String, String> {
    let resolved_window = if window_id == 0 { 1 } else { window_id };
    let payload = serde_json::json!({
        "scope": "steady_canvas_presentation_probe",
        "process_id": probe.process_id,
        "window_id": resolved_window,
        "ready_qpc_ns": probe.ready_qpc_ns.to_string(),
        "viewport": probe.viewport,
        "density": probe.density,
        "backend": probe.backend,
        "adapter": probe.adapter,
        "format": probe.format,
        "present_mode": probe.present_mode,
        "buffer_extent": probe.buffer_extent,
        "maximum_frame_latency": probe.maximum_frame_latency,
        "swap_chain_addresses": probe.swap_chain_addresses,
    });
    serde_json::to_string(&payload).map_err(|e| e.to_string())
}

pub fn write_probe_file(dir: &Path, probe: &LaunchProbeInfo, window_id: u64) -> Result<PathBuf, String> {
    let json = format_probe_json(probe, window_id)?;
    let name = probe_file_name(probe.process_id, window_id);
    let destination = dir.join(&name);
    let temp = dir.join(format!(".{name}.tmp"));
    let mut file = File::create(&temp).map_err(|e| e.to_string())?;
    file.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if fs::rename(&temp, &destination).is_err() {
        let _ = fs::remove_file(&destination);
        fs::rename(&temp, &destination).map_err(|e| e.to_string())?;
    }
    Ok(destination)
}

pub fn parse_cli_paths<I, S>(args: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut paths = Vec::new();
    let mut positional_only = false;
    for arg in args {
        let value = arg.as_ref();
        if value.is_empty() {
            continue;
        }
        if !positional_only && value == "--" {
            positional_only = true;
            continue;
        }
        if !positional_only && value.starts_with("--") {
            continue;
        }
        paths.push(PathBuf::from(value));
    }
    paths
}

pub const OPEN_PATHS_TAG: usize = 0x4341_5059;

pub fn instance_window_class(instance_key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in instance_key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("CapyCanvasGpu_{hash:016x}")
}

pub(crate) fn storage() -> Result<&'static Storage, String> {
    static STORAGE: OnceLock<Result<Storage, String>> = OnceLock::new();
    STORAGE.get_or_init(|| Storage::resolve(DEFAULT_FOLDER)).as_ref().map_err(Clone::clone)
}

pub fn roots() -> Result<&'static StorageRoots, String> {
    storage().map(Storage::roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{LanguagePreference, Theme, UiLanguage};

    #[test]
    fn load_saved_settings_reads_theme_and_language_without_modifying_file() {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("win-gpu-settings-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        let raw = r#"{"language":{"Explicit":"en"},"theme":"dark"}"#;
        fs::write(&settings_path, raw).unwrap();

        let loaded = load_saved_settings_from(&settings_path).unwrap();
        let restored = Settings::restore(&loaded);
        assert_eq!(restored.theme, Some(Theme::Dark));
        assert_eq!(
            restored.language,
            LanguagePreference::Explicit(UiLanguage::English)
        );
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), raw);
        assert!(load_saved_settings_from(&dir.join("missing.json")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_json_matches_windows_bench_contract() {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("win-gpu-probe-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let probe = LaunchProbeInfo {
            process_id: 4242,
            ready_qpc_ns: 987_654_321_012,
            viewport: [1440.0, 960.0],
            density: 2.0,
            backend: "Dx12".into(),
            adapter: "Qualcomm Adreno".into(),
            format: "Bgra8Unorm".into(),
            present_mode: "Mailbox".into(),
            buffer_extent: [2880, 1920],
            maximum_frame_latency: 2,
            swap_chain_addresses: vec!["0x1234abcd".into(), "0x5678ef00".into()],
        };

        let written = write_probe_file(&dir, &probe, 0x10020).unwrap();
        assert_eq!(
            written.file_name().and_then(|n| n.to_str()),
            Some("presentation-probe-4242-65568.json")
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&written).unwrap()).unwrap();
        assert_eq!(parsed["process_id"], serde_json::json!(4242));
        assert_eq!(parsed["window_id"], serde_json::json!(65568));
        assert_eq!(parsed["ready_qpc_ns"], serde_json::json!("987654321012"));
        assert_eq!(parsed["backend"], serde_json::json!("Dx12"));
        assert_eq!(parsed["adapter"], serde_json::json!("Qualcomm Adreno"));
        assert_eq!(parsed["format"], serde_json::json!("Bgra8Unorm"));
        assert_eq!(
            parsed["swap_chain_addresses"],
            serde_json::json!(["0x1234abcd", "0x5678ef00"])
        );
        assert_eq!(probe_file_name(4242, 0), "presentation-probe-4242-1.json");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn instance_window_class_is_stable_and_isolated_per_storage_dir() {
        let a = instance_window_class(r"C:\temp\run-1");
        let b = instance_window_class(r"C:\temp\run-2");
        assert_eq!(a, instance_window_class(r"C:\temp\run-1"));
        assert_ne!(a, b);
        assert!(a.starts_with("CapyCanvasGpu_"));
    }

    #[test]
    fn parse_cli_paths_collects_paths_and_ignores_flags() {
        let parsed = parse_cli_paths([
            "--verbose",
            r"C:\bench\heavy.capy",
            "",
            "--",
            "--literal.capy",
        ]);
        assert_eq!(
            parsed,
            vec![
                PathBuf::from(r"C:\bench\heavy.capy"),
                PathBuf::from("--literal.capy"),
            ]
        );
    }
}
