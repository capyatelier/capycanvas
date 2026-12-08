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

#[cfg(target_vendor = "apple")]
pub use apple::{
    bundle_identifier, icloud_documents_dir, probe_cloud_status, start_cloud_download,
    watch_gallery_dirs,
};

#[cfg(target_vendor = "apple")]
mod apple {
    use super::{AppleCloudStatus, classify_cloud_status, should_use_icloud_container};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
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
}
