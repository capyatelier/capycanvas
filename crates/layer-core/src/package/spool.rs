use super::storage_budget::{
    RESERVE_HEADROOM, STORAGE_UNAVAILABLE, StorageAdmission, StorageBudget, StorageFacts,
    StorageReservation,
};
use super::{ByteRange, ImmutableBacking};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const SPOOL_CHUNK_BYTES: u64 = 64 * 1024 * 1024;
const WRITE_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum SpoolError<E = String> {
    Cancelled,
    LimitExceeded,
    StorageUnavailable,
    Facts(E),
    Read(io::Error),
    Write(io::Error),
}

impl<E: std::fmt::Display> std::fmt::Display for SpoolError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Package operation cancelled"),
            Self::LimitExceeded => f.write_str("Package stream exceeds admission limit"),
            Self::StorageUnavailable => f.write_str(STORAGE_UNAVAILABLE),
            Self::Facts(err) => err.fmt(f),
            Self::Read(err) | Self::Write(err) => err.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SpoolDestination<'a> {
    Temporary { directory: &'a Path, prefix: &'a str },
    Staged { directory: &'a Path, prefix: &'a str },
}

pub struct SpooledFile {
    file: Option<File>,
    path: Option<PathBuf>,
    committed: bool,
    budget: StorageBudget,
    scope: String,
    written: u64,
}

impl SpooledFile {
    pub fn written(&self) -> u64 { self.written }
    pub fn path(&self) -> Option<&Path> { self.path.as_deref() }
    pub fn mark_committed(&mut self) { if self.path.is_some() { self.committed = true; } }
    pub fn take_file(&mut self) -> Option<File> { self.file.take() }

    fn file_mut(&mut self) -> io::Result<&mut File> {
        self.file.as_mut().ok_or_else(|| io::Error::other("Spooled file handle is unavailable"))
    }

    pub fn into_backing(self) -> Result<ImmutableBacking, String> {
        if self.file.is_none() { return Err("Spooled file handle is unavailable".into()); }
        let len = self.written;
        let source = crate::tile_io::ReadCache::process().source(len, Arc::new(SpooledRangeReader(Arc::new(self))));
        ImmutableBacking::new(Arc::new(source)).map_err(str::to_owned)
    }
}

impl Read for SpooledFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.file_mut()?.read(buf) }
}

impl Seek for SpooledFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> { self.file_mut()?.seek(pos) }
}

impl Drop for SpooledFile {
    fn drop(&mut self) {
        drop(self.file.take());
        if self.committed { return; }
        if let Some(path) = self.path.take() { let _ = fs::remove_file(path); }
        if self.written > 0 { self.budget.record_removed(&self.scope, self.written); }
    }
}

struct SpooledRangeReader(Arc<SpooledFile>);

impl crate::tile_io::RangeReader for SpooledRangeReader {
    fn allocation_bytes(&self, _: u64, length: usize) -> usize { crate::tile_io::buffer_class(length) }

    fn read(&self, offset: u64, length: usize, crc: Option<u32>, mut completion: crate::tile_io::ReadCompletion) {
        let mut bytes = completion.buffer(length);
        let result = self.0.file.as_ref().ok_or_else(|| "Spooled file handle is unavailable".to_string())
            .and_then(|file| crate::tile_io::read_exact_at(file, offset, &mut Arc::get_mut(&mut bytes).unwrap()[..length]))
            .and_then(|_| crate::tile_io::verify_crc(&bytes[..length], crc))
            .and_then(|_| ByteRange::new(bytes, 0..length).map_err(str::to_string));
        completion.complete_range(result);
    }
}

struct PartialSpool<W: Write> {
    writer: Option<BufWriter<W>>,
    path: Option<PathBuf>,
    budget: StorageBudget,
    scope: Option<String>,
    written: u64,
    disarmed: bool,
}

impl<W: Write> Drop for PartialSpool<W> {
    fn drop(&mut self) {
        if self.disarmed { return; }
        drop(self.writer.take());
        if let Some(path) = self.path.take() { let _ = fs::remove_file(path); }
        if self.written > 0 && let Some(scope) = &self.scope {
            self.budget.record_removed(scope, self.written);
        }
    }
}

fn ensure_dir(directory: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
    builder.recursive(true).create(directory)
}

fn map_write_err<E>(err: io::Error) -> SpoolError<E> {
    #[cfg(unix)]
    let full = err.kind() == ErrorKind::StorageFull || matches!(err.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT));
    #[cfg(windows)]
    let full = err.kind() == ErrorKind::StorageFull || matches!(err.raw_os_error(), Some(39 | 112));
    #[cfg(not(any(unix, windows)))]
    let full = err.kind() == ErrorKind::StorageFull;
    if full { SpoolError::StorageUnavailable } else { SpoolError::Write(err) }
}

fn admit_chunk<E>(budget: &StorageBudget, scope: &str, bytes: u64) -> Result<StorageReservation, SpoolError<E>> {
    match budget.admit(scope, bytes, RESERVE_HEADROOM) {
        StorageAdmission::Granted(reservation) => Ok(reservation),
        StorageAdmission::NeedsFacts | StorageAdmission::Refused => Err(SpoolError::StorageUnavailable),
    }
}

fn create_staged_file<E>(directory: &Path, prefix: &str) -> Result<(PathBuf, File), SpoolError<E>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    loop {
        let candidate = directory.join(format!("{prefix}-{pid}-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_write_err(err)),
        }
    }
}

fn check_cancel<E>(cancelled: &AtomicBool) -> Result<(), SpoolError<E>> {
    if cancelled.load(Ordering::Acquire) { Err(SpoolError::Cancelled) } else { Ok(()) }
}

fn read_some<E>(reader: &mut dyn Read, buf: &mut [u8], cancelled: &AtomicBool) -> Result<usize, SpoolError<E>> {
    loop {
        check_cancel(cancelled)?;
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(SpoolError::Read(err)),
        }
    }
}

pub struct BoundedSpool {
    directory: PathBuf,
    prefix: String,
    staged: bool,
    limit: u64,
    chunk_bytes: u64,
    budget: StorageBudget,
    scope: Option<String>,
}

impl BoundedSpool {
    pub fn new<E>(
        destination: SpoolDestination<'_>,
        limit: u64,
        chunk_bytes: u64,
        budget: StorageBudget,
        sample_facts: impl FnOnce(&Path) -> Result<StorageFacts, E>,
    ) -> Result<Self, SpoolError<E>> {
        let (directory, prefix, staged) = match destination {
            SpoolDestination::Temporary { directory, prefix } => (directory.to_path_buf(), prefix.to_owned(), false),
            SpoolDestination::Staged { directory, prefix } => (directory.to_path_buf(), prefix.to_owned(), true),
        };
        ensure_dir(&directory).map_err(map_write_err)?;
        let facts = sample_facts(&directory).map_err(SpoolError::Facts)?;
        let scope = facts.scope.clone();
        budget.publish(facts);
        Ok(Self { directory, prefix, staged, limit, chunk_bytes: chunk_bytes.max(1), budget, scope: Some(scope) })
    }

    pub fn in_memory(limit: u64, chunk_bytes: u64, budget: StorageBudget, scope: Option<String>) -> Self {
        Self { directory: PathBuf::new(), prefix: String::new(), staged: false, limit, chunk_bytes: chunk_bytes.max(1), budget, scope }
    }

    pub fn set_limit(&mut self, limit: u64) { self.limit = limit; }

    pub fn preflight_len(&self, len: u64) -> Result<(), SpoolError> {
        if len > self.limit { return Err(SpoolError::LimitExceeded); }
        if len > 0 && let Some(scope) = &self.scope { let _probe = admit_chunk(&self.budget, scope, len)?; }
        Ok(())
    }

    fn create_file(&self) -> Result<(Option<PathBuf>, File), SpoolError> {
        if self.staged {
            let (path, file) = create_staged_file(&self.directory, &self.prefix)?;
            Ok((Some(path), file))
        } else {
            Ok((None, crate::temp_files::anonymous(&self.directory, &self.prefix).map_err(map_write_err)?))
        }
    }

    pub fn copy(&self, reader: &mut dyn Read, cancelled: &AtomicBool) -> Result<SpooledFile, SpoolError> {
        let (file, path, written) = self.copy_with(reader, cancelled, || self.create_file())?;
        let mut spooled = SpooledFile {
            file: Some(file), path, committed: false, budget: self.budget.clone(), scope: self.scope.clone().unwrap_or_default(), written,
        };
        let file_ref = spooled.file.as_mut().unwrap();
        crate::atomic_file::sync_file(file_ref).map_err(map_write_err)?;
        file_ref.seek(SeekFrom::Start(0)).map_err(map_write_err)?;
        Ok(spooled)
    }

    pub fn copy_into<W: Write>(&self, reader: &mut dyn Read, sink: W, cancelled: &AtomicBool) -> Result<(W, u64), SpoolError> {
        let mut slot = Some(sink);
        let (writer, _, written) = self.copy_with(reader, cancelled, || {
            Ok((None, slot.take().expect("in-memory spool sink")))
        })?;
        Ok((writer, written))
    }

    fn copy_with<W: Write>(
        &self,
        reader: &mut dyn Read,
        cancelled: &AtomicBool,
        mut open: impl FnMut() -> Result<(Option<PathBuf>, W), SpoolError>,
    ) -> Result<(W, Option<PathBuf>, u64), SpoolError> {
        check_cancel(cancelled)?;
        let mut partial = PartialSpool {
            writer: None, path: None, budget: self.budget.clone(), scope: self.scope.clone(), written: 0, disarmed: false,
        };
        let mut read_buf = [0u8; WRITE_BUFFER_BYTES];
        let mut buffered = 0usize;

        loop {
            check_cancel(cancelled)?;
            if buffered == 0 {
                buffered = read_some(reader, &mut read_buf[..1], cancelled)?;
                if buffered == 0 { break; }
            }
            let remaining = self.limit.saturating_sub(partial.written);
            if remaining == 0 { return Err(SpoolError::LimitExceeded); }
            let chunk_target = self.chunk_bytes.min(remaining);
            let mut reservation = match &self.scope {
                Some(scope) => Some(admit_chunk(&self.budget, scope, chunk_target)?),
                None => None,
            };
            if partial.writer.is_none() {
                let (path, sink) = open()?;
                partial.path = path;
                partial.writer = Some(BufWriter::with_capacity(WRITE_BUFFER_BYTES, sink));
            }
            let writer = partial.writer.as_mut().expect("spool writer created");
            let mut chunk_written = 0u64;
            let mut hit_eof = false;

            while chunk_written < chunk_target {
                check_cancel(cancelled)?;
                let n = if buffered > 0 {
                    std::mem::take(&mut buffered)
                } else {
                    let want = usize::try_from(chunk_target - chunk_written).unwrap_or(read_buf.len()).min(read_buf.len());
                    read_some(reader, &mut read_buf[..want], cancelled)?
                };
                if n == 0 { hit_eof = true; break; }
                writer.write_all(&read_buf[..n]).map_err(map_write_err)?;
                chunk_written += n as u64;
            }

            check_cancel(cancelled)?;
            writer.flush().map_err(map_write_err)?;
            if chunk_written > 0 {
                if let Some(reservation) = &mut reservation {
                    reservation.written(chunk_written).map_err(|_| SpoolError::StorageUnavailable)?;
                }
                partial.written += chunk_written;
            }
            drop(reservation);
            if hit_eof { break; }
        }

        check_cancel(cancelled)?;
        let sink = match partial.writer.take() {
            Some(writer) => writer.into_inner().map_err(|err| map_write_err(err.into_error()))?,
            None => {
                let (path, sink) = open()?;
                partial.path = path;
                sink
            }
        };
        let (path, written) = (partial.path.take(), partial.written);
        partial.disarmed = true;
        Ok((sink, path, written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "capy-bounded-spool-{label}-{}",
            crate::PortableId::random()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn many_one_byte_reads_produce_one_ledger_entry_per_chunk_after_flush() {
        let dir = test_dir("one-byte-reads");
        let budget = StorageBudget::default();
        let scope = "vol-one-byte".to_string();
        let chunk_bytes = 4096u64;
        let total_bytes = (chunk_bytes * 2 + 137) as usize;
        let payload: Vec<u8> = (0..total_bytes).map(|i| (i % 251) as u8).collect();

        struct OneByteReader {
            data: Vec<u8>,
            pos: usize,
            budget: StorageBudget,
            scope: String,
            chunk_bytes: usize,
            seen_mid_first_chunk: bool,
            seen_start_second_chunk: bool,
        }

        impl Read for OneByteReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                if self.pos == self.chunk_bytes / 2 {
                    assert_eq!(self.budget.written_entries(&self.scope), 0);
                    self.seen_mid_first_chunk = true;
                }
                if self.pos == self.chunk_bytes + 1 {
                    assert_eq!(self.budget.written_entries(&self.scope), 1);
                    self.seen_start_second_chunk = true;
                }
                buf[0] = self.data[self.pos];
                self.pos += 1;
                Ok(1)
            }
        }

        let spool = BoundedSpool::new(
            SpoolDestination::Temporary { directory: &dir, prefix: "spool" },
            total_bytes as u64 + 1024,
            chunk_bytes,
            budget.clone(),
            |_| -> Result<StorageFacts, String> {
                Ok(StorageFacts {
                    scope: scope.clone(),
                    available_bytes: Some(RESERVE_HEADROOM + chunk_bytes * 4),
                    epoch: budget.sample_epoch(),
                })
            },
        )
        .unwrap();

        let mut reader = OneByteReader {
            data: payload.clone(),
            pos: 0,
            budget: budget.clone(),
            scope: scope.clone(),
            chunk_bytes: chunk_bytes as usize,
            seen_mid_first_chunk: false,
            seen_start_second_chunk: false,
        };
        let mut spooled = spool.copy(&mut reader, &AtomicBool::new(false)).unwrap();
        assert!(reader.seen_mid_first_chunk);
        assert!(reader.seen_start_second_chunk);
        assert!(spooled.path().is_none());
        assert_eq!(budget.written_entries(&scope), 3);
        assert_eq!(spooled.written(), total_bytes as u64);
        #[cfg(unix)]
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

        let mut disk = Vec::new();
        spooled.read_to_end(&mut disk).unwrap();
        assert_eq!(disk, payload);
        drop(spooled);
        assert_eq!(budget.removal(&scope).0, total_bytes as u64);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

        struct FlushOrderWriter {
            bytes: Vec<u8>,
            budget: StorageBudget,
            scope: String,
            flushes: usize,
            fail_on_flush: Option<usize>,
        }

        impl Write for FlushOrderWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                assert_eq!(
                    self.budget.written_entries(&self.scope),
                    self.flushes,
                    "ledger must not be charged before chunk bytes reach the writer"
                );
                self.bytes.extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                assert_eq!(
                    self.budget.written_entries(&self.scope),
                    self.flushes,
                    "ledger must not be charged before flush completes"
                );
                self.flushes += 1;
                if self.fail_on_flush == Some(self.flushes) {
                    return Err(io::Error::other("injected flush failure"));
                }
                Ok(())
            }
        }

        let order_budget = StorageBudget::default();
        let order_scope = "vol-flush-order".to_string();
        let order_spool = BoundedSpool::new(
            SpoolDestination::Temporary { directory: &dir, prefix: "order" },
            total_bytes as u64 + 1024,
            chunk_bytes,
            order_budget.clone(),
            |_| -> Result<StorageFacts, String> {
                Ok(StorageFacts {
                    scope: order_scope.clone(),
                    available_bytes: Some(RESERVE_HEADROOM + chunk_bytes * 4),
                    epoch: order_budget.sample_epoch(),
                })
            },
        )
        .unwrap();
        let mut order_reader = OneByteReader {
            data: payload.clone(),
            pos: 0,
            budget: order_budget.clone(),
            scope: order_scope.clone(),
            chunk_bytes: chunk_bytes as usize,
            seen_mid_first_chunk: false,
            seen_start_second_chunk: false,
        };
        let (sink, path, written) = order_spool
            .copy_with(&mut order_reader, &AtomicBool::new(false), || {
                Ok((
                    None,
                    FlushOrderWriter {
                        bytes: Vec::new(),
                        budget: order_budget.clone(),
                        scope: order_scope.clone(),
                        flushes: 0,
                        fail_on_flush: None,
                    },
                ))
            })
            .unwrap();
        assert!(path.is_none());
        assert_eq!(written, total_bytes as u64);
        assert_eq!(sink.flushes, 3);
        assert_eq!(sink.bytes, payload);
        assert_eq!(order_budget.written_entries(&order_scope), 3);

        let fail_budget = StorageBudget::default();
        let fail_scope = "vol-flush-fail".to_string();
        let fail_spool = BoundedSpool::new(
            SpoolDestination::Temporary { directory: &dir, prefix: "fail" },
            total_bytes as u64 + 1024,
            chunk_bytes,
            fail_budget.clone(),
            |_| -> Result<StorageFacts, String> {
                Ok(StorageFacts {
                    scope: fail_scope.clone(),
                    available_bytes: Some(RESERVE_HEADROOM + chunk_bytes * 4),
                    epoch: fail_budget.sample_epoch(),
                })
            },
        )
        .unwrap();
        let mut fail_cursor = io::Cursor::new(payload);
        let fail_err = fail_spool
            .copy_with(&mut fail_cursor, &AtomicBool::new(false), || {
                Ok((
                    None,
                    FlushOrderWriter {
                        bytes: Vec::new(),
                        budget: fail_budget.clone(),
                        scope: fail_scope.clone(),
                        flushes: 0,
                        fail_on_flush: Some(2),
                    },
                ))
            })
            .err()
            .expect("injected flush failure must return error");
        assert!(matches!(fail_err, SpoolError::Write(_)));
        assert_eq!(fail_budget.written_entries(&fail_scope), 1);
        assert_eq!(fail_budget.removal(&fail_scope).0, chunk_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn admission_samples_exact_directory_and_cleans_up_on_refusal_limit_and_cancel() {
        let dir = test_dir("dir-facts");
        let root_dir = dir.join("root");
        let stack_dir = root_dir.join("Stack");
        fs::create_dir_all(&stack_dir).unwrap();

        let sampled_paths = Arc::new(Mutex::new(Vec::new()));
        let sampled_clone = Arc::clone(&sampled_paths);
        let budget = StorageBudget::default();
        let facts_for_dir = |path: &Path| -> Result<StorageFacts, String> {
            sampled_clone.lock().unwrap().push(path.to_path_buf());
            let (scope, avail) = if path == stack_dir {
                ("vol-stack", RESERVE_HEADROOM + 4096)
            } else {
                ("vol-root", RESERVE_HEADROOM + 1024 * 1024)
            };
            Ok(StorageFacts {
                scope: scope.into(),
                available_bytes: Some(avail),
                epoch: budget.sample_epoch(),
            })
        };

        let spool = BoundedSpool::new(
            SpoolDestination::Staged { directory: &stack_dir, prefix: ".spool" },
            32 * 1024,
            4096,
            budget.clone(),
            facts_for_dir,
        )
        .unwrap();
        assert_eq!(*sampled_paths.lock().unwrap(), vec![stack_dir.clone()]);
        assert_eq!(spool.scope.as_deref(), Some("vol-stack"));

        let mut cursor = io::Cursor::new(vec![0xABu8; 10_000]);
        let err = spool
            .copy(&mut cursor, &AtomicBool::new(false))
            .err()
            .expect("second chunk must fail storage admission");
        assert!(matches!(err, SpoolError::StorageUnavailable));
        assert!(cursor.position() < 10_000);
        assert_eq!(fs::read_dir(&stack_dir).unwrap().count(), 0);
        assert_eq!(budget.removal("vol-stack").0, 4096);

        let limit_budget = StorageBudget::default();
        let limit_spool = BoundedSpool::new(
            SpoolDestination::Staged { directory: &root_dir, prefix: ".spool" },
            4096,
            4096,
            limit_budget.clone(),
            |_| -> Result<StorageFacts, String> {
                Ok(StorageFacts {
                    scope: "vol-limit".into(),
                    available_bytes: Some(RESERVE_HEADROOM + 1024 * 1024),
                    epoch: limit_budget.sample_epoch(),
                })
            },
        )
        .unwrap();
        let mut over = io::Cursor::new(vec![0xCDu8; 4097]);
        let limit_err = limit_spool
            .copy(&mut over, &AtomicBool::new(false))
            .err()
            .expect("input past byte limit must fail");
        assert!(matches!(limit_err, SpoolError::LimitExceeded));
        assert_eq!(fs::read_dir(&root_dir).unwrap().count(), 1);
        assert_eq!(limit_budget.removal("vol-limit").0, 4096);

        let cancel_flag = AtomicBool::new(false);
        struct CancelMidStream<'a> {
            remaining: usize,
            cancel: &'a AtomicBool,
        }
        impl Read for CancelMidStream<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.remaining == 0 {
                    return Ok(0);
                }
                let take = self.remaining.min(buf.len()).min(1024);
                buf[..take].fill(0xEF);
                self.remaining -= take;
                if self.remaining <= 2048 {
                    self.cancel.store(true, Ordering::Release);
                }
                Ok(take)
            }
        }
        let mut cancel_reader = CancelMidStream { remaining: 4096, cancel: &cancel_flag };
        let cancel_err = limit_spool
            .copy(&mut cancel_reader, &cancel_flag)
            .err()
            .expect("cancelled spool must fail");
        assert!(matches!(cancel_err, SpoolError::Cancelled));
        assert_eq!(fs::read_dir(&root_dir).unwrap().count(), 1);

        let mut committed_cursor = io::Cursor::new(vec![0x55u8; 1024]);
        let mut committed = limit_spool
            .copy(&mut committed_cursor, &AtomicBool::new(false))
            .unwrap();
        let staged_path = committed.path().expect("staged path").to_path_buf();
        assert!(staged_path.exists());
        committed.mark_committed();
        drop(committed);
        assert!(staged_path.exists());
        assert_eq!(limit_budget.removal("vol-limit").0, 4096);

        let _ = fs::remove_dir_all(&dir);
    }
}
