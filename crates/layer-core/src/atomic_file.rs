use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const WRITE_PROBE_PREFIX: &str = ".capy-write-probe";

#[derive(Debug)]
pub enum AtomicPublishError {
    AlreadyExists,
    Io(std::io::Error),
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
            Self::Other(msg) => f.write_str(msg),
        }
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
    let (temp_path, file) = create_temp_file(parent_dir, ".capy-save")?;
    let cleanup = TempCleanup(temp_path);
    let mut writer = BufWriter::new(file);
    write(&mut writer).map_err(AtomicPublishError::Other)?;
    writer
        .flush()
        .and_then(|()| crate::package::session_store::sync_file(writer.get_ref()))
        .map_err(AtomicPublishError::Io)?;
    drop(writer);
    ready().map_err(AtomicPublishError::Other)?;
    move_no_replace(&cleanup.0, path).map_err(|err| {
        if err.kind() == ErrorKind::AlreadyExists {
            AtomicPublishError::AlreadyExists
        } else {
            AtomicPublishError::Io(err)
        }
    })?;
    let _ = sync_parent_dir(parent_dir);
    Ok(())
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

pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        if try_rename_no_replace_syscall(from, to)? {
            return Ok(());
        }
        move_no_replace_fallback(from, to)
    }
    #[cfg(windows)]
    {
        move_file_ex_w(from, to, 8)
    }
}

#[cfg(unix)]
pub fn move_no_replace_fallback(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => {
            fs::remove_file(from)?;
            return Ok(());
        }
        Err(link_err) if link_err.kind() == ErrorKind::AlreadyExists => return Err(link_err),
        Err(link_err) if is_unsupported_link_errno(link_err.raw_os_error()) => {}
        Err(link_err) => return Err(link_err),
    }
    if from.is_dir() {
        if fs::symlink_metadata(to).is_ok() {
            return Err(std::io::Error::new(ErrorKind::AlreadyExists, "Destination already exists"));
        }
        return fs::rename(from, to);
    }
    copy_create_new_and_remove(from, to)
}

#[cfg(unix)]
fn copy_staged_no_replace_and_remove(
    from: &Path,
    to: &Path,
    copy: impl FnOnce(&mut File, &mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(std::io::Error::new(ErrorKind::AlreadyExists, "Destination already exists"));
    }
    let parent = to
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut src = File::open(from)?;
    let (temp_path, mut tmp) = create_temp_file(parent, ".capy-copy").map_err(|err| match err {
        AtomicPublishError::Io(io) => io,
        AtomicPublishError::AlreadyExists => {
            std::io::Error::new(ErrorKind::AlreadyExists, "Temporary file already exists")
        }
        AtomicPublishError::Other(msg) => std::io::Error::other(msg),
    })?;
    let cleanup = TempCleanup(temp_path);
    copy(&mut src, &mut tmp)?;
    crate::package::session_store::sync_file(&tmp)?;
    drop(tmp);
    if !try_rename_no_replace_syscall(&cleanup.0, to)? {
        match fs::hard_link(&cleanup.0, to) {
            Ok(()) => {}
            Err(link_err) if link_err.kind() == ErrorKind::AlreadyExists => return Err(link_err),
            Err(link_err) if is_unsupported_link_errno(link_err.raw_os_error()) => {
                if fs::symlink_metadata(to).is_ok() {
                    return Err(std::io::Error::new(
                        ErrorKind::AlreadyExists,
                        "Destination already exists",
                    ));
                }
                fs::rename(&cleanup.0, to)?;
            }
            Err(link_err) => return Err(link_err),
        }
    }
    let _ = sync_parent_dir(parent);
    fs::remove_file(from)?;
    Ok(())
}

#[cfg(unix)]
pub fn copy_create_new_and_remove(from: &Path, to: &Path) -> std::io::Result<()> {
    copy_staged_no_replace_and_remove(from, to, |src, tmp| {
        std::io::copy(src, tmp).map(drop)
    })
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

struct TempCleanup(PathBuf);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn next_temp_path(parent: &Path, prefix: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{prefix}-{}-{serial}", std::process::id()))
}

fn create_temp_file(parent: &Path, prefix: &str) -> Result<(PathBuf, File), AtomicPublishError> {
    loop {
        let candidate = next_temp_path(parent, prefix);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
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
    #[cfg(windows)]
    let (parent_dir, target_owned) = {
        let canonical = fs::canonicalize(parent_dir).map_err(|e| e.to_string())?;
        let name = path.file_name().ok_or("Invalid recovery destination")?;
        let target = canonical.join(name);
        (canonical, target)
    };
    #[cfg(windows)]
    let (parent_dir, destination) = (parent_dir.as_path(), target_owned.as_path());
    #[cfg(unix)]
    let destination = path;

    let (temp_path, file) = create_temp_file(parent_dir, ".capy-save")
        .map_err(|e| format!("Cannot save drawing: {e}"))?;
    let cleanup = TempCleanup(temp_path);
    let mut writer = BufWriter::new(file);
    write(&mut writer)?;
    writer
        .flush()
        .and_then(|()| crate::package::session_store::sync_file(writer.get_ref()))
        .map_err(|e| format!("Cannot finish saving: {e}"))?;
    drop(writer);
    ready()?;
    #[cfg(unix)]
    fs::rename(&cleanup.0, destination).map_err(|e| format!("Cannot replace drawing: {e}"))?;
    #[cfg(windows)]
    move_file_ex_w(&cleanup.0, destination, 1 | 8).map_err(|e| e.to_string())?;
    sync_parent(parent_dir).map_err(|error| crate::package::session_store::AtomicReplaceError {
        published: true,
        error,
    })?;
    Ok(())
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
    fn copy_create_new_and_remove_never_overwrites_existing_destination_and_moves_cleanly() {
        let dir = std::env::temp_dir().join(format!("capy-atomic-fallback-{}", crate::PortableId::random()));
        fs::create_dir(&dir).unwrap();
        let src = dir.join("src.capy");
        let existing = dir.join("existing.capy");
        let fresh = dir.join("fresh.capy");
        fs::write(&src, b"new-artwork").unwrap();
        fs::write(&existing, b"original-artwork").unwrap();

        let err = copy_create_new_and_remove(&src, &existing).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&existing).unwrap(), b"original-artwork");
        assert_eq!(fs::read(&src).unwrap(), b"new-artwork");

        copy_create_new_and_remove(&src, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"new-artwork");
        assert!(!src.exists());

        assert!(is_unsupported_link_errno(Some(libc::ENOTSUP)));
        assert!(is_unsupported_link_errno(Some(libc::EOPNOTSUPP)));
        assert!(!is_unsupported_link_errno(Some(libc::EEXIST)));

        let staged_src = dir.join("staged-src.capy");
        let staged_dst = dir.join("staged-dst.capy");
        fs::write(&staged_src, b"staged-bytes").unwrap();
        let failed = copy_staged_no_replace_and_remove(&staged_src, &staged_dst, |_, tmp| {
            assert!(!staged_dst.exists());
            tmp.write_all(b"partial")?;
            Err(std::io::Error::other("simulated crash"))
        })
        .unwrap_err();
        assert_eq!(failed.kind(), ErrorKind::Other);
        assert!(!staged_dst.exists());
        assert_eq!(fs::read(&staged_src).unwrap(), b"staged-bytes");
        assert!(
            fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(".capy-copy"))
        );

        copy_staged_no_replace_and_remove(&staged_src, &staged_dst, |src_file, tmp| {
            assert!(!staged_dst.exists());
            std::io::copy(src_file, tmp).map(drop)
        })
        .unwrap();
        assert_eq!(fs::read(&staged_dst).unwrap(), b"staged-bytes");
        assert!(!staged_src.exists());

        fs::remove_dir_all(dir).unwrap();
    }
}
