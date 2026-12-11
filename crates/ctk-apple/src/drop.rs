use crate::services::FILE_URL_TYPE;
use ctk_runtime::services::{DataKinds, DragSession, FileHandle};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const DROPPED_DATA: &str = "public.data";

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn files() -> DragSession { DragSession::new(DataKinds::FILES) }

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) struct Kept(Vec<Option<Option<FileHandle>>>);

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl Kept {
    pub(crate) fn new(items: usize) -> Self { Self(vec![None; items]) }

    pub(crate) fn answer(&mut self, item: usize, file: Option<FileHandle>) -> Option<Vec<FileHandle>> {
        *self.0.get_mut(item)? = Some(file);
        self.0.iter().all(Option::is_some).then(|| self.0.iter_mut().filter_map(|answer| answer.take().flatten()).collect())
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn keep(source: &Path) -> std::io::Result<FileHandle> {
    let name = source.file_name().ok_or_else(|| std::io::Error::other("The dropped item has no file name"))?;
    copy_aside(source, name).map(FileHandle::local)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn copy_aside(source: &Path, name: &OsStr) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let folder = std::env::temp_dir().join(format!("ctk-kept-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder)?;
    let kept = folder.join(name);
    std::fs::copy(source, &kept).inspect_err(|_| drop(std::fs::remove_dir_all(&folder)))?;
    Ok(kept)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn started<S: AsRef<str>>(types: &[S]) -> DragSession {
    DragSession::new(if types.iter().any(|offered| offered.as_ref() == FILE_URL_TYPE) { DataKinds::FILES } else { DataKinds::empty() })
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
        let drag = started(&["public.utf8-plain-text", FILE_URL_TYPE]);
        assert!(drag.accepts());
        let files: Vec<_> = ["file:///Users/painter/My%20Photos/beach.heic", "file://localhost/tmp/a.capy", "https://example.org/b.png"]
            .into_iter().filter_map(file).collect();
        assert_eq!(files, [FileHandle::local("/Users/painter/My Photos/beach.heic"), FileHandle::local("/tmp/a.capy")]);
        let dropped = drag.input(DropPhase::Drop, [4., 5.], Some(files), 3);
        assert_eq!(dropped.payload.map(|payload| payload.files.len()), Some(2));
        dropped.feedback.decide(false);
        assert!(!drag.accepts(), "the app's refusal reaches the shell's drag");
    }

    #[test]
    fn dropped_items_are_kept_beside_their_name_before_the_provider_deletes_them() {
        let provided = std::env::temp_dir().join(format!("capy-provider-{}", std::process::id()));
        std::fs::create_dir_all(&provided).unwrap();
        let source = provided.join("Beach day.heic");
        std::fs::write(&source, b"heic").unwrap();
        let [first, second] = [keep(&source).unwrap(), keep(&source).unwrap()];
        std::fs::remove_dir_all(&provided).unwrap();
        assert_eq!((first.name(), second.name()), ("Beach day.heic", "Beach day.heic"));
        assert_ne!(first.local_path(), second.local_path(), "each drop keeps its own copy");
        assert_eq!(std::fs::read(first.local_path().unwrap()).unwrap(), b"heic");
        assert!(files().accepts() && keep(Path::new("/")).is_err());
        let mut kept = Kept::new(3);
        assert_eq!(kept.answer(2, Some(second.clone())), None);
        assert_eq!(kept.answer(1, None), None, "a failed item still answers");
        assert_eq!(kept.answer(0, Some(first.clone())), Some(vec![first.clone(), second.clone()]), "files keep the dragged order");
        for kept in [first, second] { std::fs::remove_dir_all(kept.local_path().unwrap().parent().unwrap()).unwrap(); }
    }
}
