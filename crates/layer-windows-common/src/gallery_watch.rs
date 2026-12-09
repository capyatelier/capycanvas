use std::path::PathBuf;
use std::sync::Arc;

#[cfg(any(target_os = "windows", test))]
const WRITE_PROBE_PREFIX: &str = ".capy-write-probe-";

#[cfg(any(target_os = "windows", test))]
fn notify_buffer_has_non_probe_change(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    let mut offset = 0usize;
    while offset + 12 <= buf.len() {
        let next_offset = u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap()) as usize;
        let name_bytes = u32::from_le_bytes(buf[offset + 8..offset + 12].try_into().unwrap()) as usize;
        let name_start = offset + 12;
        let Some(name_end) = name_start.checked_add(name_bytes) else {
            return true;
        };
        if name_end > buf.len() {
            return true;
        }
        let units: Vec<u16> = buf[name_start..name_end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let name = String::from_utf16_lossy(&units);
        let base = name.rsplit(['\\', '/']).next().unwrap_or(name.as_str());
        if !base.starts_with(WRITE_PROBE_PREFIX) {
            return true;
        }
        if next_offset == 0 {
            break;
        }
        offset = match offset.checked_add(next_offset) {
            Some(next) if next > offset => next,
            _ => return true,
        };
    }
    false
}

#[cfg(target_os = "windows")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
    };
    use windows::core::HSTRING;

    const WATCH_BUFFER_BYTES: usize = 8192;

    struct SendHandle(HANDLE);
    unsafe impl Send for SendHandle {}
    unsafe impl Sync for SendHandle {}
    impl SendHandle {
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    pub struct WindowsGalleryWatcher {
        stop_event: SendHandle,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for WindowsGalleryWatcher {
        fn drop(&mut self) {
            let _ = unsafe { SetEvent(self.stop_event.0) };
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            let _ = unsafe { CloseHandle(self.stop_event.0) };
        }
    }

    fn watchable_dir(root: &Path) -> Option<PathBuf> {
        let mut cursor = Some(root);
        while let Some(path) = cursor {
            if path.is_dir() {
                return Some(path.to_path_buf());
            }
            cursor = path.parent();
        }
        None
    }

    struct DirWatch {
        dir: HANDLE,
        event: HANDLE,
        overlapped: Box<OVERLAPPED>,
        buffer: Box<[u8; WATCH_BUFFER_BYTES]>,
        pending: bool,
    }

    impl DirWatch {
        fn open(path: &Path) -> Option<Self> {
            let extended = crate::storage::extended_path(path);
            let wide = HSTRING::from(extended.as_path());
            let dir = unsafe {
                CreateFileW(
                    &wide,
                    FILE_LIST_DIRECTORY.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                    None,
                )
            }
            .ok()?;
            if dir == INVALID_HANDLE_VALUE {
                return None;
            }
            let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
                let _ = unsafe { CloseHandle(dir) };
                return None;
            };
            let mut overlapped = Box::new(OVERLAPPED::default());
            overlapped.hEvent = event;
            Some(Self {
                dir,
                event,
                overlapped,
                buffer: Box::new([0u8; WATCH_BUFFER_BYTES]),
                pending: false,
            })
        }

        fn arm(&mut self) -> bool {
            let _ = unsafe { ResetEvent(self.event) };
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_SIZE;
            let result = unsafe {
                ReadDirectoryChangesW(
                    self.dir,
                    self.buffer.as_mut_ptr().cast(),
                    self.buffer.len() as u32,
                    true,
                    filter,
                    None,
                    Some(&mut *self.overlapped),
                    None,
                )
            };
            match result {
                Ok(()) => {
                    self.pending = true;
                    true
                }
                Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {
                    self.pending = true;
                    true
                }
                Err(_) => {
                    self.pending = false;
                    false
                }
            }
        }

        fn close(self) {
            if self.pending {
                let _ = unsafe { CancelIoEx(self.dir, Some(&*self.overlapped)) };
                let mut bytes = 0u32;
                let _ = unsafe { GetOverlappedResult(self.dir, &*self.overlapped, &mut bytes, true) };
            }
            let _ = unsafe { CloseHandle(self.event) };
            let _ = unsafe { CloseHandle(self.dir) };
        }
    }

    pub fn watch(roots: &[PathBuf], wake: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send + Sync>> {
        let mut dirs = Vec::new();
        for root in roots {
            if let Some(dir) = watchable_dir(root)
                && !dirs.contains(&dir)
            {
                dirs.push(dir);
            }
        }
        if dirs.is_empty() {
            return None;
        }
        let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_thread = SendHandle(stop);
        let thread = std::thread::Builder::new()
            .name("capy-gallery-watch".into())
            .spawn(move || {
                let stop_handle = stop_thread.raw();
                let mut watches: Vec<DirWatch> = dirs
                    .iter()
                    .filter_map(|dir| DirWatch::open(dir))
                    .collect();
                for watch in &mut watches {
                    watch.arm();
                }
                if watches.is_empty() {
                    return;
                }
                let mut handles = Vec::with_capacity(watches.len() + 1);
                loop {
                    handles.clear();
                    handles.push(stop_handle);
                    for watch in &watches {
                        if watch.pending {
                            handles.push(watch.event);
                        }
                    }
                    if handles.len() <= 1 {
                        break;
                    }
                    let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                    if waited == WAIT_OBJECT_0 {
                        break;
                    }
                    let idx = waited.0.wrapping_sub(WAIT_OBJECT_0.0);
                    if idx >= 1 && (idx as usize) < handles.len() {
                        let signalled = handles[idx as usize];
                        let mut changed = false;
                        for watch in &mut watches {
                            if watch.event == signalled {
                                let mut bytes = 0u32;
                                let ok = unsafe {
                                    GetOverlappedResult(watch.dir, &*watch.overlapped, &mut bytes, false)
                                }
                                .is_ok();
                                watch.pending = false;
                                if ok {
                                    let len = (bytes as usize).min(watch.buffer.len());
                                    if super::notify_buffer_has_non_probe_change(&watch.buffer[..len]) {
                                        changed = true;
                                    }
                                    watch.arm();
                                }
                            }
                        }
                        if changed {
                            wake();
                        }
                    } else {
                        break;
                    }
                }
                for watch in watches {
                    watch.close();
                }
            })
            .ok()?;
        Some(Box::new(WindowsGalleryWatcher {
            stop_event: SendHandle(stop),
            thread: Some(thread),
        }))
    }
}

#[cfg(target_os = "windows")]
pub fn watch(roots: &[PathBuf], wake: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send + Sync>> {
    imp::watch(roots, wake)
}

#[cfg(not(target_os = "windows"))]
pub fn watch(_roots: &[PathBuf], _wake: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send + Sync>> {
    None
}

#[cfg(test)]
mod tests {
    use super::notify_buffer_has_non_probe_change;

    fn encode_notify_records(names: &[&str]) -> Vec<u8> {
        let mut buf = Vec::new();
        for (idx, name) in names.iter().enumerate() {
            let start = buf.len();
            let wide: Vec<u16> = name.encode_utf16().collect();
            let name_bytes = (wide.len() * 2) as u32;
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&1u32.to_le_bytes());
            buf.extend_from_slice(&name_bytes.to_le_bytes());
            for unit in wide {
                buf.extend_from_slice(&unit.to_le_bytes());
            }
            while buf.len() % 4 != 0 {
                buf.push(0);
            }
            if idx + 1 < names.len() {
                let next_offset = (buf.len() - start) as u32;
                buf[start..start + 4].copy_from_slice(&next_offset.to_le_bytes());
            }
        }
        buf
    }

    #[test]
    fn write_probe_notify_records_do_not_wake_watcher() {
        let probe_only = encode_notify_records(&[".capy-write-probe-1234-0", "Capy Canvas\\.capy-write-probe-1234-1"]);
        assert!(!notify_buffer_has_non_probe_change(&probe_only));
        let mixed = encode_notify_records(&[".capy-write-probe-1234-0", "Capy Canvas\\Sketch.capy"]);
        assert!(notify_buffer_has_non_probe_change(&mixed));
        assert!(notify_buffer_has_non_probe_change(&[]));
    }
}
