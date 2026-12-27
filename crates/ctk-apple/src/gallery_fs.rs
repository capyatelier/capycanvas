#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleCloudStatus {
    Local,
    Evicted,
    Downloading,
    Uploading,
    Conflict,
}

pub fn should_use_icloud_container(
    release_identity: bool,
    expected_bundle_id: &str,
    bundle_id: Option<&str>,
) -> bool {
    release_identity && bundle_id == Some(expected_bundle_id)
}

pub fn classify_cloud_status(
    is_ubiquitous: bool,
    has_conflicts: bool,
    is_uploading: bool,
    is_downloading: bool,
    download_status: Option<&str>,
) -> AppleCloudStatus {
    if !is_ubiquitous {
        return AppleCloudStatus::Local;
    }
    if has_conflicts {
        return AppleCloudStatus::Conflict;
    }
    if is_downloading {
        return AppleCloudStatus::Downloading;
    }
    if download_status == Some("NSURLUbiquitousItemDownloadingStatusNotDownloaded") {
        return AppleCloudStatus::Evicted;
    }
    if is_uploading {
        return AppleCloudStatus::Uploading;
    }
    AppleCloudStatus::Local
}

pub const BOOKMARK_TOKEN_PREFIX: &str = "bookmark:";

pub fn encode_bookmark_token(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(BOOKMARK_TOKEN_PREFIX.len() + bytes.len() * 2);
    out.push_str(BOOKMARK_TOKEN_PREFIX);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_bookmark_token(token: &str) -> Option<Vec<u8>> {
    let hex = token.strip_prefix(BOOKMARK_TOKEN_PREFIX)?;
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(target_vendor = "apple")]
pub use apple::{
    bundle_identifier, bundle_resource_dir, create_folder_bookmark, icloud_documents_dir, probe_cloud_status,
    resolve_folder_bookmark, start_cloud_download, watch_gallery_dirs,
};

#[cfg(target_vendor = "apple")]
mod apple {
    use super::{
        AppleCloudStatus, classify_cloud_status, decode_bookmark_token, encode_bookmark_token,
        should_use_icloud_container,
    };
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{ClassType, msg_send, sel};
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};
    use std::ffi::{CStr, CString};
    use std::os::fd::RawFd;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    pub fn bundle_identifier() -> Option<String> {
        let class = AnyClass::get(c"NSBundle")?;
        let bundle: Retained<AnyObject> = unsafe { msg_send![class, mainBundle] };
        let id: Option<Retained<NSString>> = unsafe { msg_send![&*bundle, bundleIdentifier] };
        id.map(|s| s.to_string())
    }

    pub fn bundle_resource_dir() -> Option<PathBuf> {
        let class = AnyClass::get(c"NSBundle")?;
        let bundle: Retained<AnyObject> = unsafe { msg_send![class, mainBundle] };
        let url: Option<Retained<NSURL>> = unsafe { msg_send![&*bundle, resourceURL] };
        let path: Option<Retained<NSString>> =
            url.as_ref().and_then(|u| unsafe { msg_send![&**u, path] });
        path.map(|p| PathBuf::from(p.to_string()))
    }

    pub fn icloud_documents_dir(release_identity: bool, expected_bundle_id: &str) -> Option<PathBuf> {
        if !should_use_icloud_container(release_identity, expected_bundle_id, bundle_identifier().as_deref()) {
            return None;
        }
        let fm_class = AnyClass::get(c"NSFileManager")?;
        let fm: Retained<AnyObject> = unsafe { msg_send![fm_class, defaultManager] };
        let url: Option<Retained<NSURL>> = unsafe {
            msg_send![&*fm, URLForUbiquityContainerIdentifier: Option::<&NSString>::None]
        };
        let path: Option<Retained<NSString>> =
            url.as_ref().and_then(|u| unsafe { msg_send![&**u, path] });
        path.map(|p| PathBuf::from(p.to_string()).join("Documents"))
    }

    fn ns_bool(dict: &NSDictionary<NSString, AnyObject>, key: &NSString) -> bool {
        let Some(val) = dict.objectForKey(key) else {
            return false;
        };
        let responds: bool = unsafe { msg_send![&*val, respondsToSelector: sel!(boolValue)] };
        if !responds {
            return false;
        }
        unsafe { msg_send![&*val, boolValue] }
    }

    fn ns_str(dict: &NSDictionary<NSString, AnyObject>, key: &NSString) -> Option<String> {
        let val = dict.objectForKey(key)?;
        let responds: bool = unsafe { msg_send![&*val, respondsToSelector: sel!(UTF8String)] };
        if !responds {
            return None;
        }
        let ptr: *const std::ffi::c_char = unsafe { msg_send![&*val, UTF8String] };
        if ptr.is_null() {
            return None;
        }
        unsafe { CStr::from_ptr(ptr) }.to_str().ok().map(str::to_owned)
    }

    pub fn probe_cloud_status(path: &Path) -> AppleCloudStatus {
        let url = crate::services::file_url(path);
        let k_ubiq = NSString::from_str("NSURLIsUbiquitousItemKey");
        let k_status = NSString::from_str("NSURLUbiquitousItemDownloadingStatusKey");
        let k_down = NSString::from_str("NSURLUbiquitousItemIsDownloadingKey");
        let k_up = NSString::from_str("NSURLUbiquitousItemIsUploadingKey");
        let k_conflict = NSString::from_str("NSURLUbiquitousItemHasUnresolvedConflictsKey");
        let keys = NSArray::from_slice(&[
            &*k_ubiq,
            &*k_status,
            &*k_down,
            &*k_up,
            &*k_conflict,
        ]);
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let values: Option<Retained<NSDictionary<NSString, AnyObject>>> = unsafe {
            msg_send![&*url, resourceValuesForKeys: &*keys, error: &mut err]
        };
        let Some(values) = values else {
            return AppleCloudStatus::Local;
        };
        let is_ubiquitous = ns_bool(&values, &k_ubiq);
        let has_conflicts = ns_bool(&values, &k_conflict);
        let is_uploading = ns_bool(&values, &k_up);
        let is_downloading = ns_bool(&values, &k_down);
        let download_status = ns_str(&values, &k_status);
        classify_cloud_status(
            is_ubiquitous,
            has_conflicts,
            is_uploading,
            is_downloading,
            download_status.as_deref(),
        )
    }

    pub fn start_cloud_download(path: &Path) -> Result<(), String> {
        let fm_class = AnyClass::get(c"NSFileManager")
            .ok_or_else(|| "NSFileManager unavailable".to_owned())?;
        let fm: Retained<AnyObject> = unsafe { msg_send![fm_class, defaultManager] };
        let url = crate::services::file_url(path);
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let ok: bool = unsafe {
            msg_send![&*fm, startDownloadingUbiquitousItemAtURL: &*url, error: &mut err]
        };
        if ok {
            Ok(())
        } else if !err.is_null() {
            let desc: Option<Retained<NSString>> = unsafe { msg_send![err, localizedDescription] };
            Err(desc
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Could not download file from iCloud".to_owned()))
        } else {
            Err("Could not download file from iCloud".to_owned())
        }
    }

    struct SecurityScope(Retained<NSURL>);

    unsafe impl Send for SecurityScope {}
    unsafe impl Sync for SecurityScope {}

    impl Drop for SecurityScope {
        fn drop(&mut self) {
            unsafe {
                self.0.stopAccessingSecurityScopedResource();
            }
        }
    }

    fn create_bookmark_for_url(url: &NSURL) -> Result<String, String> {
        let options: usize = if cfg!(target_os = "macos") { 1 << 11 } else { 0 };
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let data: Option<Retained<NSData>> = unsafe {
            msg_send![
                url,
                bookmarkDataWithOptions: options,
                includingResourceValuesForKeys: Option::<&NSArray<NSString>>::None,
                relativeToURL: Option::<&NSURL>::None,
                error: &mut err
            ]
        };
        let Some(data) = data else {
            let message = if !err.is_null() {
                let desc: Option<Retained<NSString>> = unsafe { msg_send![err, localizedDescription] };
                desc.map(|s| s.to_string()).unwrap_or_else(|| "Could not save folder access".to_owned())
            } else {
                "Could not save folder access".to_owned()
            };
            return Err(message);
        };
        Ok(encode_bookmark_token(unsafe { data.as_bytes_unchecked() }))
    }

    pub fn create_folder_bookmark(path: &Path) -> Result<String, String> {
        let url = crate::services::file_url(path);
        let started: bool = unsafe { url.startAccessingSecurityScopedResource() };
        let result = create_bookmark_for_url(&url);
        if started {
            unsafe {
                url.stopAccessingSecurityScopedResource();
            }
        }
        result
    }

    pub type FolderScope = Box<dyn Send + Sync>;

    pub fn resolve_folder_bookmark(
        token: &str,
    ) -> Result<(PathBuf, Option<FolderScope>, Option<String>), String> {
        if !token.starts_with(super::BOOKMARK_TOKEN_PREFIX) {
            if token.is_empty() {
                return Err("Folder bookmark is empty".to_owned());
            }
            return Ok((PathBuf::from(token), None, None));
        }
        let bytes = decode_bookmark_token(token).ok_or_else(|| "Invalid folder bookmark".to_owned())?;
        let data = NSData::with_bytes(&bytes);
        let options: usize = if cfg!(target_os = "macos") { 1 << 10 } else { 0 };
        let mut stale = Bool::NO;
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let url: Option<Retained<NSURL>> = unsafe {
            msg_send![
                NSURL::class(),
                URLByResolvingBookmarkData: &*data,
                options: options,
                relativeToURL: Option::<&NSURL>::None,
                bookmarkDataIsStale: &mut stale,
                error: &mut err
            ]
        };
        let Some(url) = url else {
            return Err("Folder access expired".to_owned());
        };
        let started: bool = unsafe { url.startAccessingSecurityScopedResource() };
        let path: Option<Retained<NSString>> = unsafe { msg_send![&*url, path] };
        let Some(path) = path.map(|s| PathBuf::from(s.to_string())) else {
            if started {
                unsafe { url.stopAccessingSecurityScopedResource(); }
            }
            return Err("Folder path unavailable".to_owned());
        };
        let refreshed = if stale.as_bool() {
            create_bookmark_for_url(&url).ok()
        } else {
            None
        };
        let guard: Option<FolderScope> = started.then(|| Box::new(SecurityScope(url)) as FolderScope);
        Ok((path, guard, refreshed))
    }

    struct KqueueWatcher {
        stop_write: RawFd,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for KqueueWatcher {
        fn drop(&mut self) {
            let byte = [1u8];
            unsafe {
                let _ = libc::write(self.stop_write, byte.as_ptr().cast(), 1);
                let _ = libc::close(self.stop_write);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn collect_watch_dirs(roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for root in roots {
            if root.is_dir() {
                dirs.push(root.clone());
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            dirs.push(path);
                        }
                    }
                }
            } else if let Some(parent) = root.parent()
                && parent.is_dir()
            {
                dirs.push(parent.to_path_buf());
            }
        }
        dirs
    }

    fn open_and_register_dirs(kq: RawFd, roots: &[PathBuf]) -> Vec<RawFd> {
        let mut fds = Vec::new();
        let mut changes = Vec::new();
        for dir in collect_watch_dirs(roots) {
            let Ok(cpath) = CString::new(dir.as_os_str().as_encoded_bytes()) else {
                continue;
            };
            let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
            if fd < 0 {
                continue;
            }
            fds.push(fd);
            changes.push(libc::kevent {
                ident: fd as usize,
                filter: libc::EVFILT_VNODE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: libc::NOTE_WRITE
                    | libc::NOTE_RENAME
                    | libc::NOTE_DELETE
                    | libc::NOTE_EXTEND
                    | libc::NOTE_ATTRIB,
                data: 0,
                udata: std::ptr::null_mut(),
            });
        }
        if !changes.is_empty() {
            let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            unsafe {
                libc::kevent(
                    kq,
                    changes.as_ptr(),
                    changes.len() as i32,
                    std::ptr::null_mut(),
                    0,
                    &zero,
                );
            }
        }
        fds
    }

    fn close_fds(fds: Vec<RawFd>) {
        for fd in fds {
            unsafe {
                let _ = libc::close(fd);
            }
        }
    }

    pub fn watch_gallery_dirs(
        roots: &[PathBuf],
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Box<dyn Send + Sync>> {
        if roots.is_empty() {
            return None;
        }
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return None;
        }
        let mut pipe_fds = [0 as RawFd; 2];
        if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
            unsafe {
                let _ = libc::close(kq);
            }
            return None;
        }
        let stop_read = pipe_fds[0];
        let stop_write = pipe_fds[1];
        let stop_event = libc::kevent {
            ident: stop_read as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        if unsafe { libc::kevent(kq, &stop_event, 1, std::ptr::null_mut(), 0, &zero) } < 0 {
            unsafe {
                let _ = libc::close(stop_read);
                let _ = libc::close(stop_write);
                let _ = libc::close(kq);
            }
            return None;
        }
        let roots = roots.to_vec();
        let thread = std::thread::Builder::new()
            .name("ctk-apple-gallery-watch".into())
            .spawn(move || {
                let mut dir_fds = open_and_register_dirs(kq, &roots);
                let mut events = [libc::kevent {
                    ident: 0,
                    filter: 0,
                    flags: 0,
                    fflags: 0,
                    data: 0,
                    udata: std::ptr::null_mut(),
                }; 16];
                loop {
                    let count = unsafe {
                        libc::kevent(
                            kq,
                            std::ptr::null(),
                            0,
                            events.as_mut_ptr(),
                            events.len() as i32,
                            std::ptr::null(),
                        )
                    };
                    if count < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                    let mut stop = false;
                    for event in &events[..count as usize] {
                        if event.ident == stop_read as usize {
                            stop = true;
                            break;
                        }
                    }
                    if stop {
                        break;
                    }
                    close_fds(dir_fds);
                    dir_fds = open_and_register_dirs(kq, &roots);
                    wake();
                }
                close_fds(dir_fds);
                unsafe {
                    let _ = libc::close(stop_read);
                    let _ = libc::close(kq);
                }
            })
            .ok()?;
        Some(Box::new(KqueueWatcher {
            stop_write,
            thread: Some(thread),
        }))
    }
}

#[cfg(not(target_vendor = "apple"))]
#[allow(dead_code)]
pub fn probe_cloud_status(_path: &std::path::Path) -> AppleCloudStatus {
    AppleCloudStatus::Local
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icloud_container_requires_release_identity_and_release_bundle_id() {
        let release_id = "com.example.App";
        assert!(should_use_icloud_container(true, release_id, Some(release_id)));
        assert!(!should_use_icloud_container(false, release_id, Some(release_id)));
        assert!(!should_use_icloud_container(true, release_id, Some("com.example.App.dev")));
        assert!(!should_use_icloud_container(true, release_id, None));
    }

    #[test]
    fn cloud_status_maps_ubiquitous_resource_values() {
        assert_eq!(
            classify_cloud_status(false, true, true, true, Some("NSURLUbiquitousItemDownloadingStatusNotDownloaded")),
            AppleCloudStatus::Local
        );
        assert_eq!(
            classify_cloud_status(true, true, false, false, Some("NSURLUbiquitousItemDownloadingStatusCurrent")),
            AppleCloudStatus::Conflict
        );
        assert_eq!(
            classify_cloud_status(true, false, false, true, Some("NSURLUbiquitousItemDownloadingStatusNotDownloaded")),
            AppleCloudStatus::Downloading
        );
        assert_eq!(
            classify_cloud_status(true, false, false, false, Some("NSURLUbiquitousItemDownloadingStatusNotDownloaded")),
            AppleCloudStatus::Evicted
        );
        assert_eq!(
            classify_cloud_status(true, false, true, false, Some("NSURLUbiquitousItemDownloadingStatusCurrent")),
            AppleCloudStatus::Uploading
        );
        assert_eq!(
            classify_cloud_status(true, false, false, false, Some("NSURLUbiquitousItemDownloadingStatusCurrent")),
            AppleCloudStatus::Local
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn folder_bookmark_round_trips_a_real_security_scope() {
        struct TestFolder(std::path::PathBuf);

        impl Drop for TestFolder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ctk-folder-bookmark-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let folder = TestFolder(dir);
        let dir = folder.0.canonicalize().unwrap();
        std::fs::write(dir.join("drawing"), b"bookmark round trip").unwrap();

        let token = create_folder_bookmark(&dir).unwrap();
        assert!(token.starts_with(BOOKMARK_TOKEN_PREFIX));
        let (resolved, scope, _) = resolve_folder_bookmark(&token).unwrap();
        assert_eq!(resolved.canonicalize().unwrap(), dir);
        assert!(scope.is_some(), "Resolved folder bookmark did not grant a security scope");
        assert_eq!(std::fs::read(resolved.join("drawing")).unwrap(), b"bookmark round trip");
        drop(scope);

        assert!(resolve_folder_bookmark("").is_err());
        let (legacy, scope, refreshed) = resolve_folder_bookmark(dir.to_str().unwrap()).unwrap();
        assert_eq!(legacy, dir);
        assert!(scope.is_none());
        assert!(refreshed.is_none());
        assert!(resolve_folder_bookmark(&encode_bookmark_token(b"not a bookmark")).is_err());

        drop(folder);
        assert!(!dir.exists());
    }

    #[test]
    fn bookmark_token_round_trips_bytes_and_rejects_corrupt_input() {
        let sample = [0x00, 0x1a, 0xfe, 0x7b, 0xff];
        let token = encode_bookmark_token(&sample);
        assert_eq!(token, "bookmark:001afe7bff");
        assert_eq!(decode_bookmark_token(&token).as_deref(), Some(sample.as_slice()));
        for invalid in ["", "bookmark:", "bookmark:abc", "bookmark:zz", "/Users/painter/Comics"] {
            assert_eq!(decode_bookmark_token(invalid), None, "{invalid}");
        }
    }
}
