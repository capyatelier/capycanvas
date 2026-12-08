use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

const WATCH_MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

pub struct GalleryWatcher {
    stop_write: i32,
    thread: Option<JoinHandle<()>>,
}

impl Drop for GalleryWatcher {
    fn drop(&mut self) {
        let byte = [1u8];
        unsafe {
            let _ = libc::write(self.stop_write, byte.as_ptr().cast(), 1);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        unsafe {
            let _ = libc::close(self.stop_write);
        }
    }
}

pub fn watch(roots: &[PathBuf], wake: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send + Sync>> {
    let inotify_fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if inotify_fd < 0 {
        return None;
    }
    let mut pipe_fds = [-1i32; 2];
    let pipe_ok = unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if pipe_ok != 0 {
        unsafe {
            let _ = libc::close(inotify_fd);
        }
        return None;
    }
    let (stop_read, stop_write) = (pipe_fds[0], pipe_fds[1]);
    let watch_roots = roots.to_vec();
    let mut watched = HashSet::new();
    sync_watches(inotify_fd, &watch_roots, &mut watched);
    let thread = std::thread::Builder::new()
        .name("capy-gallery-watch".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                let mut fds = [
                    libc::pollfd { fd: inotify_fd, events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: stop_read, events: libc::POLLIN, revents: 0 },
                ];
                let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                if ready < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if (fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                    break;
                }
                if (fds[0].revents & libc::POLLIN) != 0 {
                    let mut saw_event = false;
                    loop {
                        let read = unsafe {
                            libc::read(inotify_fd, buf.as_mut_ptr().cast(), buf.len())
                        };
                        if read <= 0 {
                            break;
                        }
                        saw_event = true;
                    }
                    if saw_event {
                        sync_watches(inotify_fd, &watch_roots, &mut watched);
                        wake();
                    }
                }
            }
            unsafe {
                let _ = libc::close(inotify_fd);
                let _ = libc::close(stop_read);
            }
        })
        .ok();
    let Some(thread) = thread else {
        unsafe {
            let _ = libc::close(inotify_fd);
            let _ = libc::close(stop_read);
            let _ = libc::close(stop_write);
        }
        return None;
    };
    Some(Box::new(GalleryWatcher { stop_write, thread: Some(thread) }))
}

fn sync_watches(inotify_fd: i32, roots: &[PathBuf], watched: &mut HashSet<PathBuf>) {
    for root in roots {
        if root.is_dir() {
            add_watch(inotify_fd, root, watched);
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let Some(name_str) = name.to_str() else { continue };
                    let path = entry.path();
                    if path.is_dir() && (!name_str.starts_with('.') || name_str == ".recently-deleted") {
                        add_watch(inotify_fd, &path, watched);
                    }
                }
            }
        } else if let Some(parent) = root.parent().filter(|parent| parent.is_dir()) {
            add_watch(inotify_fd, parent, watched);
        }
    }
}

fn add_watch(inotify_fd: i32, path: &Path, watched: &mut HashSet<PathBuf>) {
    if watched.contains(path) {
        return;
    }
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let wd = unsafe { libc::inotify_add_watch(inotify_fd, c_path.as_ptr(), WATCH_MASK) };
    if wd >= 0 {
        watched.insert(path.to_path_buf());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn inotify_watcher_wakes_on_file_creation_and_stops_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "capy-gallery-watch-test-{}",
            layer_core::PortableId::random()
        ));
        fs::create_dir_all(&dir).unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let watcher = watch(std::slice::from_ref(&dir), Arc::new(move || {
            counter.fetch_add(1, Ordering::AcqRel);
        }))
        .expect("inotify watcher starts");

        fs::write(dir.join("External.capy"), b"test").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while wakes.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(wakes.load(Ordering::Acquire) > 0);
        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }
}
