use ctk_runtime::services::{DataKinds, DragSession, FileHandle};
use std::path::PathBuf;

const FILE_URL: &str = "public.file-url";

pub(crate) fn started<S: AsRef<str>>(types: &[S]) -> DragSession {
    DragSession::new(if types.iter().any(|offered| offered.as_ref() == FILE_URL) { DataKinds::FILES } else { DataKinds::empty() })
}

pub(crate) fn file(url: &str) -> Option<FileHandle> {
    let path = url.strip_prefix("file://")?;
    let path = percent_encoding::percent_decode_str(path.strip_prefix("localhost").unwrap_or(path)).decode_utf8().ok()?;
    Some(PathBuf::from(path.as_ref())).filter(|path| path.is_absolute()).map(FileHandle::local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::services::DropPhase;

    #[test]
    fn dragged_file_urls_become_shared_drop_input_with_the_app_verdict() {
        assert!(!started(&["public.utf8-plain-text"]).wanted());
        let drag = started(&["public.utf8-plain-text", FILE_URL]);
        assert!(drag.accepts());
        let files: Vec<_> = ["file:///Users/painter/My%20Photos/beach.heic", "file://localhost/tmp/a.capy", "https://example.org/b.png"]
            .into_iter().filter_map(file).collect();
        assert_eq!(files, [FileHandle::local("/Users/painter/My Photos/beach.heic"), FileHandle::local("/tmp/a.capy")]);
        let dropped = drag.input(DropPhase::Drop, [4., 5.], Some(files), 3);
        assert_eq!(dropped.payload.map(|payload| payload.files.len()), Some(2));
        dropped.feedback.decide(false);
        assert!(!drag.accepts(), "the app's refusal reaches the shell's drag");
    }
}
