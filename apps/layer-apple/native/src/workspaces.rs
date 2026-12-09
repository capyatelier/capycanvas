//! Runs the shared workspace controller on the drawing owner. SQLite stays on
//! the Rust storage worker; this owner only polls its replies.
use super::*;
use layer_workspace::{ImportPayload, ImportSource, PackageKind, StoreError, StoreWorker, WorkspaceController, WorkspaceInput};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::FromRawFd;
use std::sync::{Arc, Mutex};

#[derive(Debug)]
struct FdImportSource(Mutex<Option<std::fs::File>>);

impl ImportSource for FdImportSource {
    fn read_bounded(&self, limit: usize) -> Result<Vec<u8>, StoreError> {
        let mut file = self
            .0
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| StoreError::invalid("Missing package payload."))?;
        let _ = file.seek(SeekFrom::Start(0));
        let mut buf = Vec::new();
        let read = file
            .take(limit as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| StoreError::new(layer_workspace::ErrorKind::Unavailable, e.to_string()))?;
        if read > limit {
            return Err(StoreError::invalid("The package exceeds the supported size."));
        }
        Ok(buf)
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
impl CapyApple {
    pub(crate) fn workspace(&mut self, request: Value) -> Result<Value, String> {
        let time = now();
        if request["type"] == "start" && self.workspaces.is_none() {
            let directory = request["directory"]
                .as_str()
                .ok_or("Workspace storage directory is missing")?;
            let scene = request["scene"].as_str().unwrap_or("default");
            let store =
                StoreWorker::shared(std::path::Path::new(directory)).map_err(|e| e.to_string())?;
            let read_only = self.host.session.set_workspace_read_only(true);
            self.host.publish_change(read_only);
            let platform = self.host.session.state().platform;
            let wake = self.workspace_wake.as_ref().ok_or("Workspace wake is not registered")?.signal();
            let controller = WorkspaceController::new_localized(store, platform, time, self.host.session.localization().clone(), wake)
                .with_resume_key(format!("apple:scene:{scene}"), time);
            self.workspaces = Some(controller);
        }
        let Some(c) = &mut self.workspaces else {
            return Ok(Value::Null);
        };
        let changes = self.host.take_service_changes();
        c.observe_regions(&mut self.host.session, changes, time);
        if request["type"] == "capture" {
            return serde_json::to_value(self.host.session.capture_workspace()?)
                .map_err(|e| e.to_string());
        }
        if request["type"] == "import_fd" {
            let fd = request["fd"]
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .filter(|&fd| fd >= 0)
                .ok_or("Invalid workspace package descriptor")?;
            let file = unsafe { std::fs::File::from_raw_fd(fd) };
            let kind: PackageKind = serde_json::from_value(request["kind"].clone()).map_err(|e| e.to_string())?;
            let before = self.host.session.state().revision;
            match c.import_payload(
                &mut self.host.session,
                ImportPayload::Handle(Arc::new(FdImportSource(Mutex::new(Some(file))))),
                kind,
                time,
            ) {
                Ok(change) => self.host.apply_change(before, change),
                Err(error) => c.set_error(error),
            }
        } else if !matches!(request["type"].as_str(), Some("start" | "tick")) {
            let input: WorkspaceInput =
                serde_json::from_value(request).map_err(|e| e.to_string())?;
            let before = self.host.session.state().revision;
            match c.input(&mut self.host.session, input, time) {
                Ok(change) => self.host.apply_change(before, change),
                Err(error) => c.set_error(error),
            }
        }
        let before = self.host.session.state().revision;
        let change = c.tick(&mut self.host.session, time);
        self.host.apply_change(before, change);
        Ok(json!({"view": c.view, "wake": change.needs_present(), "refresh": change.regions != 0}))
    }
}
