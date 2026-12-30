use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const WRITE_PROBE_PREFIX: &str = ".capy-write-probe";

#[derive(Debug)]
pub enum AtomicPublishError {
    AlreadyExists,
    Io(std::io::Error),
    SyncDir(String),
    Other(String),
}

impl AtomicPublishError {
    pub fn is_already_exists(&self) -> bool {
        matches!(self, Self::AlreadyExists)
            || matches!(self, Self::Io(err) if err.kind() == ErrorKind::AlreadyExists)
    }
}

impl std::fmt::Display for AtomicPublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyExists => f.write_str("File already exists"),
            Self::Io(err) => err.fmt(f),
            Self::SyncDir(msg) | Self::Other(msg) => f.write_str(msg),
        }
    }
}

pub struct StagedFile {
    temp: TempCleanup,
    parent_dir: PathBuf,
}

impl StagedFile {
    pub fn write(
        parent_dir: &Path,
        write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ) -> Result<Self, AtomicPublishError> {
        let dir = if parent_dir.as_os_str().is_empty() { Path::new(".") } else { parent_dir };
        #[cfg(windows)]
        let dir = fs::canonicalize(dir).map_err(AtomicPublishError::Io)?;
        #[cfg(not(windows))]
        let dir = dir.to_path_buf();
        let (path, file) = create_temp_file(&dir, ".capy-save")?;
        Self::write_to(TempCleanup { path, remove_parent: false }, file, dir, write)
    }

    pub fn write_named_in_temp(name: &str, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>) -> Result<Self, AtomicPublishError> {
        let file_name = Path::new(name).file_name().ok_or_else(|| AtomicPublishError::Other("Invalid file name".into()))?;
        let dir = loop {
            let candidate = next_temp_path(&std::env::temp_dir(), "ctk-save");
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(AtomicPublishError::Io(err)),
            }
        };
        let temp = TempCleanup { path: dir.join(file_name), remove_parent: true };
        let file = open_new_file(&temp.path).map_err(AtomicPublishError::Io)?;
        Self::write_to(temp, file, dir, write)
    }

    fn write_to(temp: TempCleanup, file: File, parent_dir: PathBuf, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>) -> Result<Self, AtomicPublishError> {
        let mut writer = BufWriter::new(file);
        write(&mut writer).map_err(AtomicPublishError::Other)?;
        writer.flush().and_then(|()| crate::package::session_store::sync_file(writer.get_ref())).map_err(AtomicPublishError::Io)?;
        drop(writer);
        Ok(Self { temp, parent_dir })
    }

    pub fn path(&self) -> &Path { &self.temp.path }

    pub fn publish(&mut self, target: &Path, no_replace: bool) -> Result<(), AtomicPublishError> {
        self.publish_with_sync(target, no_replace, sync_parent_dir)
    }

    fn publish_with_sync(
        &mut self,
        target: &Path,
        no_replace: bool,
        sync_parent: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), AtomicPublishError> {
        #[cfg(windows)]
        let target_owned = self.parent_dir.join(
            target.file_name().ok_or_else(|| AtomicPublishError::Other("Invalid destination".into()))?,
        );
        #[cfg(windows)]
        let destination = target_owned.as_path();
        #[cfg(unix)]
        let destination = target;
        if no_replace {
            move_no_replace(&self.temp.path, destination).map_err(|err| {
                if err.kind() == ErrorKind::AlreadyExists {
                    AtomicPublishError::AlreadyExists
                } else {
                    AtomicPublishError::Io(err)
                }
            })?;
        } else {
            #[cfg(unix)]
            fs::rename(&self.temp.path, destination).map_err(AtomicPublishError::Io)?;
            #[cfg(windows)]
            move_file_ex_w(&self.temp.path, destination, 1 | 8).map_err(AtomicPublishError::Io)?;
        }
        sync_parent(&self.parent_dir).map_err(AtomicPublishError::SyncDir)
    }
}

#[cfg(unix)]
pub fn atomic_write_checked(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    atomic_write_outcome(path, write, ready).map_err(|error| error.error)
}

pub(crate) fn atomic_write_outcome(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<(), crate::package::session_store::AtomicReplaceError> {
    publish_using(path, write, ready, sync_parent_dir)
}

pub fn sync_file(file: &File) -> std::io::Result<()> {
    crate::package::session_store::sync_file(file)
}

pub fn sync_dir(parent: &Path) -> Result<(), String> {
    sync_parent_dir(parent)
}

pub fn atomic_publish_no_replace(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<(), AtomicPublishError> {
    let parent = path
        .parent()
        .ok_or_else(|| AtomicPublishError::Other("Choose a destination folder".into()))?;
    let parent_dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let mut staged = StagedFile::write(parent_dir, write)?;
    ready().map_err(AtomicPublishError::Other)?;
    staged.publish(path, true)
}

#[cfg(unix)]
fn try_rename_no_replace_syscall(from: &Path, to: &Path) -> std::io::Result<bool> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        const RENAME_NOREPLACE: libc::c_uint = 1;
        let c_from = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "NUL byte in path"))?;
        let c_to = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "NUL byte in path"))?;
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                c_from.as_ptr(),
                libc::AT_FDCWD,
                c_to.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            return Ok(false);
        }
        Err(err)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        const RENAME_EXCL: libc::c_uint = 0x0000_0004;
        unsafe extern "C" {
            fn renamex_np(
                from: *const libc::c_char,
                to: *const libc::c_char,
                flags: libc::c_uint,
            ) -> libc::c_int;
        }
        let c_from = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "NUL byte in path"))?;
        let c_to = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "NUL byte in path"))?;
        let rc = unsafe { renamex_np(c_from.as_ptr(), c_to.as_ptr(), RENAME_EXCL) };
        if rc == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOTSUP | libc::ENOSYS | libc::EINVAL)
        ) {
            return Ok(false);
        }
        Err(err)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        let _ = (from, to);
        Ok(false)
    }
}

#[cfg(unix)]
fn is_unsupported_link_errno(raw: Option<i32>) -> bool {
    matches!(
        raw,
        Some(code)
            if code == libc::ENOSYS
                || code == libc::EOPNOTSUPP
                || code == libc::ENOTSUP
                || code == libc::EPERM
                || code == libc::EINVAL
    )
}

#[cfg(unix)]
struct Placeholder<'a> {
    path: &'a Path,
    is_dir: bool,
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl<'a> Placeholder<'a> {
    fn claim(path: &'a Path, is_dir: bool) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = if is_dir {
            fs::create_dir(path)?;
            fs::symlink_metadata(path)?
        } else {
            let file = OpenOptions::new().write(true).create_new(true).open(path)?;
            file.metadata()?
        };
        Ok(Self { path, is_dir, dev: meta.dev(), ino: meta.ino() })
    }

    fn release(self) {
        use std::os::unix::fs::MetadataExt;
        if let Ok(current) = fs::symlink_metadata(self.path)
            && current.dev() == self.dev
            && current.ino() == self.ino
        {
            if self.is_dir && current.is_dir() {
                let _ = fs::remove_dir(self.path);
            } else if !self.is_dir && current.is_file() && current.len() == 0 {
                let _ = fs::remove_file(self.path);
            }
        }
    }

    fn rename_from(self, from: &Path) -> std::io::Result<()> {
        if let Err(err) = fs::rename(from, self.path) {
            self.release();
            return Err(err);
        }
        Ok(())
    }
}

pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        if try_rename_no_replace_syscall(from, to)? {
            return Ok(());
        }
        let is_dir = fs::symlink_metadata(from)?.is_dir();
        if !is_dir {
            match fs::hard_link(from, to) {
                Ok(()) => {
                    fs::remove_file(from)?;
                    return Ok(());
                }
                Err(link_err) if link_err.kind() == ErrorKind::AlreadyExists => return Err(link_err),
                Err(link_err) if is_unsupported_link_errno(link_err.raw_os_error()) => {}
                Err(link_err) => return Err(link_err),
            }
        }
        Placeholder::claim(to, is_dir)?.rename_from(from)
    }
    #[cfg(windows)]
    {
        move_file_ex_w(from, to, 8)
    }
}

pub fn can_write_dir(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        if !fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return false;
        }
        let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        #[cfg(target_os = "android")]
        let flags = 0;
        #[cfg(not(target_os = "android"))]
        let flags = libc::AT_EACCESS;
        unsafe {
            libc::faccessat(
                libc::AT_FDCWD,
                c_path.as_ptr(),
                libc::W_OK | libc::X_OK,
                flags,
            ) == 0
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
        const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        if !fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return false;
        }
        for _ in 0..8 {
            let probe = next_temp_path(path, WRITE_PROBE_PREFIX);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_TEMPORARY)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&probe)
            {
                Ok(file) => {
                    drop(file);
                    return true;
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(_) => return false,
            }
        }
        false
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

pub fn is_same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta_a = match fs::symlink_metadata(a) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        let meta_b = match fs::symlink_metadata(b) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        Ok(meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        #[repr(C)]
        struct ByHandleFileInformation {
            file_attributes: u32,
            creation_time: [u32; 2],
            last_access_time: [u32; 2],
            last_write_time: [u32; 2],
            volume_serial_number: u32,
            file_size_high: u32,
            file_size_low: u32,
            number_of_links: u32,
            file_index_high: u32,
            file_index_low: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFileInformationByHandle(
                file: *mut std::ffi::c_void,
                info: *mut ByHandleFileInformation,
            ) -> i32;
        }
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_SHARE_ALL: u32 = 1 | 2 | 4;
        let open = |path: &Path| {
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_ALL)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
        };
        let file_a = match open(a) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        let file_b = match open(b) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        let mut info_a = std::mem::MaybeUninit::<ByHandleFileInformation>::uninit();
        let mut info_b = std::mem::MaybeUninit::<ByHandleFileInformation>::uninit();
        let ok_a = unsafe { GetFileInformationByHandle(file_a.as_raw_handle(), info_a.as_mut_ptr()) };
        let ok_b = unsafe { GetFileInformationByHandle(file_b.as_raw_handle(), info_b.as_mut_ptr()) };
        if ok_a == 0 || ok_b == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let info_a = unsafe { info_a.assume_init() };
        let info_b = unsafe { info_b.assume_init() };
        Ok(info_a.volume_serial_number == info_b.volume_serial_number
            && info_a.file_index_high == info_b.file_index_high
            && info_a.file_index_low == info_b.file_index_low)
    }
}

pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    if from == to {
        return Ok(());
    }
    if is_same_file(from, to).unwrap_or(false) {
        let parent = from
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let temp = loop {
            let candidate = next_temp_path(parent, ".capy-rename");
            match move_no_replace(from, &candidate) {
                Ok(()) => break candidate,
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };
        if let Err(err) = move_no_replace(&temp, to) {
            let _ = move_no_replace(&temp, from);
            return Err(err);
        }
        let _ = sync_parent_dir(parent);
        return Ok(());
    }
    move_no_replace(from, to)?;
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = sync_parent_dir(parent);
    }
    Ok(())
}

#[cfg(windows)]
fn move_file_ex_w(from: &Path, to: &Path, flags: u32) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from_wide: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to_wide: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileExW(from_wide.as_ptr(), to_wide.as_ptr(), flags) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct TempCleanup {
    path: PathBuf,
    remove_parent: bool,
}

impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        if self.remove_parent && let Some(parent) = self.path.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

fn next_temp_path(parent: &Path, prefix: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{prefix}-{}-{serial}", std::process::id()))
}

fn open_new_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn create_temp_file(parent: &Path, prefix: &str) -> Result<(PathBuf, File), AtomicPublishError> {
    loop {
        let candidate = next_temp_path(parent, prefix);
        match open_new_file(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(AtomicPublishError::Io(err)),
        }
    }
}

fn sync_parent_dir(parent: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| format!("Cannot finish saving: {e}"))
    }
    #[cfg(windows)]
    {
        let _ = parent;
        Ok(())
    }
}

fn publish_using(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ready: impl FnOnce() -> Result<(), String>,
    sync_parent: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), crate::package::session_store::AtomicReplaceError> {
    let parent = path.parent().ok_or("Choose a destination folder")?;
    let parent_dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let mut staged = StagedFile::write(parent_dir, write).map_err(|err| match err {
        AtomicPublishError::Io(e) => format!("Cannot save drawing: {e}"),
        AtomicPublishError::Other(msg) => msg,
        other => other.to_string(),
    })?;
    ready()?;
    staged.publish_with_sync(path, false, sync_parent).map_err(|err| match err {
        AtomicPublishError::SyncDir(error) => {
            crate::package::session_store::AtomicReplaceError { published: true, error }
        }
        AtomicPublishError::Io(e) => format!("Cannot replace drawing: {e}").into(),
        other => other.to_string().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::io::{Seek, SeekFrom};

    #[cfg(unix)]
    #[test]
    fn seekable_output_checks_cancellation_before_publication() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-export-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("image.tif");
        fs::write(&path, b"original").unwrap();
        let write = |file: &mut BufWriter<File>| {
            file.write_all(b"head payload").unwrap();
            file.seek(SeekFrom::Start(0)).unwrap();
            file.write_all(b"TIFF").unwrap();
            Ok(())
        };
        let error = atomic_write_checked(&path, write, || Err("Cancelled".into())).unwrap_err();
        assert_eq!(error, "Cancelled");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        atomic_write_checked(&path, write, || Ok(())).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"TIFF payload");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn publication_errors_record_whether_the_destination_was_replaced() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-outcome-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("manifest.json");
        fs::write(&path, b"old").unwrap();
        let write = |file: &mut BufWriter<File>| file.write_all(b"removed").map_err(|e| e.to_string());
        let failed_write = publish_using(&path, |_| Err("encode failed".into()), || Ok(()), |_| Ok(())).unwrap_err();
        assert!(!failed_write.published);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let cancelled = publish_using(&path, write, || Err("cancelled".into()), |_| Ok(())).unwrap_err();
        assert!(!cancelled.published);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let unsynchronized = publish_using(&path, write, || Ok(()), |_| Err("directory sync failed".into())).unwrap_err();
        assert!(unsynchronized.published);
        assert_eq!(unsynchronized.error, "directory sync failed");
        assert_eq!(fs::read(&path).unwrap(), b"removed");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        atomic_write_outcome(&path, write, || Ok(())).unwrap();
        let rename_failed = publish_using(&dir, write, || Ok(()), |_| Ok(())).unwrap_err();
        assert!(!rename_failed.published);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn move_and_publish_no_replace_never_overwrite_existing_destination() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-noreplace-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();
        let src = dir.join("src.capy");
        let dst = dir.join("dst.capy");
        fs::write(&src, b"source").unwrap();
        fs::write(&dst, b"existing").unwrap();

        let err = move_no_replace(&src, &dst).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&src).unwrap(), b"source");
        assert_eq!(fs::read(&dst).unwrap(), b"existing");

        let pub_err = atomic_publish_no_replace(
            &dst,
            |buf| buf.write_all(b"replacement").map_err(|e| e.to_string()),
            || Ok(()),
        )
        .unwrap_err();
        assert!(pub_err.is_already_exists());
        assert_eq!(fs::read(&dst).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

        let free = dir.join("fresh.capy");
        atomic_publish_no_replace(
            &free,
            |buf| buf.write_all(b"fresh").map_err(|e| e.to_string()),
            || Ok(()),
        )
        .unwrap();
        assert_eq!(fs::read(&free).unwrap(), b"fresh");

        let moved = dir.join("moved.capy");
        rename_no_replace(&src, &moved).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(&moved).unwrap(), b"source");

        let sync_fail_path = dir.join("sync-fail.capy");
        let mut staged = StagedFile::write(&dir, |buf| buf.write_all(b"synced").map_err(|e| e.to_string())).unwrap();
        let sync_err = staged.publish_with_sync(&sync_fail_path, true, |_| Err("dir sync failed".into())).unwrap_err();
        assert!(matches!(sync_err, AtomicPublishError::SyncDir(msg) if msg == "dir sync failed"));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn can_write_dir_checks_effective_write_access() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-write-check-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();
        assert!(can_write_dir(&dir));
        let file = dir.join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        assert!(!can_write_dir(&file));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_dir = dir.join("ro");
            fs::create_dir(&ro_dir).unwrap();
            fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
            let running_as_root = unsafe { libc::geteuid() == 0 };
            if !running_as_root {
                assert!(!can_write_dir(&ro_dir));
                let foreign_0755 = Path::new("/usr");
                if let Ok(meta) = fs::metadata(foreign_0755)
                    && meta.is_dir()
                    && !meta.permissions().readonly()
                {
                    assert!(
                        !can_write_dir(foreign_0755),
                        "0755 directory owned by another user must not report writable"
                    );
                }
            }
            fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();
        }

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetFileAttributesW(path: *const u16) -> u32;
                fn SetFileAttributesW(path: *const u16, attrs: u32) -> i32;
            }
            const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
            const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
            let ro_attr = dir.join("readonly-attr");
            fs::create_dir(&ro_attr).unwrap();
            let wide: Vec<u16> = ro_attr.as_os_str().encode_wide().chain(Some(0)).collect();
            let before = unsafe { GetFileAttributesW(wide.as_ptr()) };
            assert_ne!(before, INVALID_FILE_ATTRIBUTES);
            assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), before | FILE_ATTRIBUTE_READONLY) }, 0);
            assert!(fs::metadata(&ro_attr).unwrap().permissions().readonly());
            assert!(can_write_dir(&ro_attr));
            assert!(fs::read_dir(&ro_attr).unwrap().next().is_none());
            assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), before & !FILE_ATTRIBUTE_READONLY) }, 0);
        }

        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn placeholder_claim_refuses_existing_entries_and_keeps_their_bytes() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-claim-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();

        let existing_file = dir.join("existing.capy");
        fs::write(&existing_file, b"original-artwork").unwrap();
        assert_eq!(Placeholder::claim(&existing_file, false).err().unwrap().kind(), ErrorKind::AlreadyExists);
        assert_eq!(Placeholder::claim(&existing_file, true).err().unwrap().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&existing_file).unwrap(), b"original-artwork");

        let existing_dir = dir.join("existing-folder");
        fs::create_dir(&existing_dir).unwrap();
        fs::write(existing_dir.join("inside.capy"), b"folder-artwork").unwrap();
        assert_eq!(Placeholder::claim(&existing_dir, true).err().unwrap().kind(), ErrorKind::AlreadyExists);
        assert_eq!(Placeholder::claim(&existing_dir, false).err().unwrap().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(existing_dir.join("inside.capy")).unwrap(), b"folder-artwork");

        assert!(is_unsupported_link_errno(Some(libc::ENOTSUP)));
        assert!(is_unsupported_link_errno(Some(libc::EOPNOTSUPP)));
        assert!(!is_unsupported_link_errno(Some(libc::EEXIST)));

        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn placeholder_release_keeps_filled_replaced_or_non_empty_entries() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-release-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();

        let empty_file = dir.join("empty.capy");
        Placeholder::claim(&empty_file, false).unwrap().release();
        assert!(!empty_file.exists());

        let empty_dir = dir.join("empty-dir");
        Placeholder::claim(&empty_dir, true).unwrap().release();
        assert!(!empty_dir.exists());

        let filled_file = dir.join("filled.capy");
        let claimed = Placeholder::claim(&filled_file, false).unwrap();
        fs::write(&filled_file, b"rival-bytes").unwrap();
        claimed.release();
        assert_eq!(fs::read(&filled_file).unwrap(), b"rival-bytes");

        let replaced_file = dir.join("replaced.capy");
        let other = dir.join("other-inode.capy");
        let claimed = Placeholder::claim(&replaced_file, false).unwrap();
        fs::write(&other, b"").unwrap();
        fs::rename(&other, &replaced_file).unwrap();
        claimed.release();
        assert!(replaced_file.exists());

        let non_empty_dir = dir.join("non-empty-dir");
        let claimed = Placeholder::claim(&non_empty_dir, true).unwrap();
        fs::write(non_empty_dir.join("stay.capy"), b"stay").unwrap();
        claimed.release();
        assert_eq!(fs::read(non_empty_dir.join("stay.capy")).unwrap(), b"stay");

        let replaced_dir = dir.join("replaced-dir");
        let other_dir = dir.join("other-dir");
        let claimed = Placeholder::claim(&replaced_dir, true).unwrap();
        fs::create_dir(&other_dir).unwrap();
        fs::rename(&other_dir, &replaced_dir).unwrap();
        claimed.release();
        assert!(replaced_dir.is_dir());

        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn placeholder_rename_from_moves_files_and_folders_and_cleans_up_on_failure() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-rename-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();

        let missing_src = dir.join("missing.capy");
        let dst_missing = dir.join("dst-missing.capy");
        let err = Placeholder::claim(&dst_missing, false).unwrap().rename_from(&missing_src).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert!(!dst_missing.exists());

        let missing_dir = dir.join("missing-dir");
        let dst_dir_missing = dir.join("dst-dir-missing");
        let err = Placeholder::claim(&dst_dir_missing, true).unwrap().rename_from(&missing_dir).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert!(!dst_dir_missing.exists());

        let src_file = dir.join("src.capy");
        let dst_file = dir.join("dst.capy");
        fs::write(&src_file, b"artwork-bytes").unwrap();
        Placeholder::claim(&dst_file, false).unwrap().rename_from(&src_file).unwrap();
        assert!(!src_file.exists());
        assert_eq!(fs::read(&dst_file).unwrap(), b"artwork-bytes");

        let src_dir = dir.join("src-folder");
        let dst_dir = dir.join("dst-folder");
        fs::create_dir(&src_dir).unwrap();
        fs::write(src_dir.join("child.capy"), b"child-bytes").unwrap();
        Placeholder::claim(&dst_dir, true).unwrap().rename_from(&src_dir).unwrap();
        assert!(!src_dir.exists());
        assert_eq!(fs::read(dst_dir.join("child.capy")).unwrap(), b"child-bytes");

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn staged_named_temp_file_cleans_up_parent_on_drop_and_after_move() {
        assert!(StagedFile::write_named_in_temp("", |_| Ok(())).is_err());
        assert!(StagedFile::write_named_in_temp("..", |_| Ok(())).is_err());

        let staged = StagedFile::write_named_in_temp("nested/Sketch.capy", |w| w.write_all(b"drawing").map_err(|e| e.to_string())).unwrap();
        let path = staged.path().to_path_buf();
        let folder = path.parent().unwrap().to_path_buf();
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("Sketch.capy"));
        assert_eq!(fs::read(&path).unwrap(), b"drawing");
        drop(staged);
        assert!(!path.exists());
        assert!(!folder.exists());

        let moved = StagedFile::write_named_in_temp("Moved.capy", |w| w.write_all(b"moved-bytes").map_err(|e| e.to_string())).unwrap();
        let src = moved.path().to_path_buf();
        let src_dir = src.parent().unwrap().to_path_buf();
        let dst_dir = std::env::temp_dir().join(format!("capy-atomic-moved-{}", crate::PortableId::random()));
        fs::create_dir(&dst_dir).unwrap();
        let dst = dst_dir.join("Moved.capy");
        fs::rename(&src, &dst).unwrap();
        drop(moved);
        assert!(!src_dir.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"moved-bytes");
        fs::remove_dir_all(dst_dir).unwrap();
    }
}
