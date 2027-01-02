use super::*;
use layer_core::package::codec::{CapturedPreview, PreparedPackage};
use layer_core::package::preview::Preview;
use layer_core::{Document, DocumentNames, Editor, PortableId};
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GALLERY_TRASH_RETENTION_MS, GalleryAccessState, GalleryCapabilities, GalleryEntryId, GalleryFolderKind, GalleryItem,
    GalleryRef, GalleryRoute, GallerySidebarKind, GalleryState, TrashIndex, TrashRecord,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter, Localizer, UiLanguage};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use futures_util::future::{join, poll_immediate};

fn block<T>(fut: impl std::future::Future<Output = T>) -> T { pollster::block_on(fut) }

pub(super) fn moves(change: impl std::future::Future<Output = GalleryChange>) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
    let change = block(change);
    change.first_error().cloned().map_or_else(|| Ok(change.moved()), Err)
}

fn renames(change: impl std::future::Future<Output = GalleryChange>) -> Result<GalleryRef, GalleryBackendError> { moves(change).map(|mut moved| moved.remove(0).1) }

fn write_pkg(
    backend: &dyn GalleryBackend,
    id: &GalleryRef,
    expected: Option<&DestinationFingerprint>,
    device: &str,
    bytes: Vec<u8>,
) -> Result<GallerySaveResult, GalleryBackendError> {
    let known: Vec<_> = expected.cloned().into_iter().collect();
    let guard = ReadyGuard::new(Ok(WritePermit::without_storage()));
    let target = if expected.is_some() { WriteTo::Over { known: &known, guard: &guard } } else { WriteTo::New };
    block(backend.write_package(id, target, device, &AtomicBool::new(false), Box::new(move |w| w.write_all(&bytes).map_err(|e| e.to_string()))))
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("capy-gallery-host-{label}-{}", PortableId::random()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_package_bytes(size: [u32; 2], color: [u8; 4]) -> Vec<u8> {
    let doc = Document::new(PortableId::random(), size[0], size[1], DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
    let capture = Editor::new(doc).capture(1, Default::default()).unwrap();
    let pixels: Arc<[u8]> = color.into_iter().cycle().take(4 * 4 * 4).collect::<Vec<_>>().into();
    let captured = CapturedPreview {
        checkpoint: capture.checkpoint,
        context: capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone(),
        preview: Preview::from_rgba([4, 4], pixels).unwrap(),
    };
    let cancel = AtomicBool::new(false);
    let mut out = Vec::new();
    PreparedPackage::prepare(&capture, Some(captured), &cancel).unwrap().write(&mut out, &cancel).unwrap();
    out
}

#[derive(Clone)]
struct MemFile { bytes: Vec<u8>, modified_ms: u64 }

#[derive(Default)]
struct MemFolderData {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, MemFile>,
    access: Option<GalleryAccessState>,
}

type BeforeCommitHook = Box<dyn FnOnce(&mut BTreeMap<FolderId, MemFolderData>) + Send>;
type MemCloudProbe = Arc<dyn Fn(&FolderId, &str) -> CloudState + Send + Sync>;

#[derive(Clone, Copy, PartialEq)]
enum Fault { Stays, GoneAnyway, GoesDark, Dark }

struct MemoryStore {
    trash: Option<FolderId>,
    faults: Mutex<BTreeMap<String, Fault>>,
    folders: Vec<StoreFolder>,
    case_insensitive: bool,
    data: Mutex<BTreeMap<FolderId, MemFolderData>>,
    cloud_probe: Option<MemCloudProbe>,
    before_commit: Mutex<Option<BeforeCommitHook>>,
    tamper_next_write: Mutex<Option<Vec<u8>>>,
    unreachable_dir: Mutex<Option<&'static str>>,
    reads: AtomicUsize,
}

impl MemoryStore {
    fn new(with_fallback: bool, case_insensitive: bool) -> Self {
        let mut folders = vec![StoreFolder {
            id: FolderId::primary(), role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None }, initial_access: GalleryAccessState::Ready,
        }];
        let mut data = BTreeMap::from([(FolderId::primary(), MemFolderData::default())]);
        if with_fallback {
            folders.push(StoreFolder {
                id: FolderId::fallback(), role: FolderRole::Fallback,
                kind: GalleryFolderKind::OnDevice, initial_access: GalleryAccessState::Ready,
            });
            data.insert(FolderId::fallback(), MemFolderData::default());
        }
        Self { trash: None, faults: Mutex::default(), folders, case_insensitive, data: Mutex::new(data), cloud_probe: None, before_commit: Mutex::new(None), tamper_next_write: Mutex::new(None), unreachable_dir: Mutex::new(None), reads: AtomicUsize::new(0) }
    }

    fn with_trash(mut self, trash: FolderId) -> Self {
        self.data.lock().unwrap().insert(trash.clone(), MemFolderData::default());
        self.trash = Some(trash);
        self
    }
    fn fail(&self, rel: &str, fault: Fault) { self.faults.lock().unwrap().insert(rel.to_owned(), fault); }
    fn fault(&self, rel: &str) -> Option<Fault> { self.faults.lock().unwrap().get(rel).copied() }
    fn with_cloud_probe(mut self, probe: MemCloudProbe) -> Self { self.cloud_probe = Some(probe); self }
    fn set_access(&self, folder: &FolderId, access: GalleryAccessState) { self.data.lock().unwrap().entry(folder.clone()).or_default().access = Some(access); }
    fn put_dir(&self, folder: &FolderId, rel: &str) { self.data.lock().unwrap().entry(folder.clone()).or_default().dirs.insert(rel.to_owned()); }
    fn put_file(&self, folder: &FolderId, rel: &str, bytes: Vec<u8>, ms: u64) { Self::put_file_in(&mut self.data.lock().unwrap(), folder, rel, bytes, ms); }
    fn read_bytes(&self, folder: &FolderId, rel: &str) -> Option<Vec<u8>> { self.data.lock().unwrap().get(folder)?.files.get(rel).map(|m| m.bytes.clone()) }
    fn has_dir(&self, folder: &FolderId, rel: &str) -> bool { self.data.lock().unwrap().get(folder).is_some_and(|f| f.dirs.contains(rel)) }
    fn is_empty_folder(&self, folder: &FolderId) -> bool { self.data.lock().unwrap().get(folder).is_none_or(|f| f.dirs.is_empty() && f.files.is_empty()) }
    fn inject_before_commit(&self, hook: BeforeCommitHook) { *self.before_commit.lock().unwrap() = Some(hook); }
    fn tamper_next_write(&self, bytes: Vec<u8>) { *self.tamper_next_write.lock().unwrap() = Some(bytes); }
    fn fire_before_commit(&self, data: &mut BTreeMap<FolderId, MemFolderData>) { if let Some(h) = self.before_commit.lock().unwrap().take() { h(data); } }
    fn cloud_of(&self, folder: &FolderId, rel: &str) -> CloudState { self.cloud_probe.as_ref().map_or(CloudState::Local, |p| p(folder, rel)) }

    fn put_file_in(data: &mut BTreeMap<FolderId, MemFolderData>, folder: &FolderId, rel: &str, bytes: Vec<u8>, modified_ms: u64) {
        let entry = data.entry(folder.clone()).or_default();
        let (dir, _) = split_rel(rel);
        if !dir.is_empty() {
            let mut prefix = String::new();
            for part in dir.split('/') {
                if !prefix.is_empty() { prefix.push('/'); }
                prefix.push_str(part);
                entry.dirs.insert(prefix.clone());
            }
        }
        entry.files.insert(rel.to_owned(), MemFile { bytes, modified_ms });
    }

    fn find_file(&self, fd: &MemFolderData, rel: &str) -> Option<String> {
        if fd.files.contains_key(rel) { return Some(rel.to_owned()); }
        self.case_insensitive.then(|| fd.files.keys().find(|k| layer_ui::gallery::naming::names_collide(k, rel)).cloned()).flatten()
    }

    fn find_dir(&self, fd: &MemFolderData, rel: &str) -> Option<String> {
        if fd.dirs.contains(rel) { return Some(rel.to_owned()); }
        self.case_insensitive.then(|| fd.dirs.iter().find(|k| layer_ui::gallery::naming::names_collide(k, rel)).cloned()).flatten()
    }
}

pub(super) fn check_over(over: Over<'_>, existing: Option<&[u8]>, rel: &str) -> Result<(), GalleryBackendError> {
    match (over, existing) {
        (Over::Exactly(_, _), None) => Err(GalleryBackendError::NotFound(rel.to_owned())),
        (Over::Exactly(seen, _), Some(bytes)) if DestinationFingerprint::read(bytes).unwrap() == *seen => Ok(()),
        (Over::Nothing | Over::Exactly(_, _), Some(_)) => Err(GalleryBackendError::AlreadyExists(rel.to_owned())),
        (Over::Nothing, None) | (Over::Anything, _) => Ok(()),
    }
}

impl SaveStore for MemoryStore {
    fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
        Box::pin(async move { Ok(stems_from_entries(self.list(folder, rel_dir).await?.so_far())) })
    }

    fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        let StagedStoreWrite::Bytes(bytes_slice, fp) = staged else {
            return ready(Err(GalleryBackendError::Io("Staged bytes unavailable".into())));
        };
        let (bytes_vec, fingerprint) = (bytes_slice.clone(), fp.clone());
        let mut guard = self.data.lock().unwrap();
        self.fire_before_commit(&mut guard);
        let Some(fd) = guard.get_mut(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        if self.find_dir(fd, rel).is_some() { return ready(Err(GalleryBackendError::Io("Is a directory".into()))); }
        let old = self.find_file(fd, rel);
        if let Err(refused) = check_over(over, old.as_ref().map(|old| fd.files[old].bytes.as_slice()), rel) {
            return ready(Err(refused));
        }
        let len = bytes_vec.len() as u64;
        if let Some(old) = old && old != rel { fd.files.remove(&old); }
        let modified_ms = if matches!(over, Over::Nothing) { 1_000 } else { 2_000 };
        let stored = self.tamper_next_write.lock().unwrap().take().unwrap_or(bytes_vec);
        Self::put_file_in(&mut guard, folder, rel, stored, modified_ms);
        ready(Ok(StoreWriteMeta { fingerprint, modified_ms, bytes: len, local_path: None, actual_rel_path: None }))
    }

    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
        Box::pin(default_observe_file(self, folder, rel_path, limit))
    }
}

impl GalleryStore for MemoryStore {
    fn stage_write<'a>(&'a self, _folder: &'a FolderId, _rel_dir: &'a str, _create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
        let mut buf = Vec::new();
        let mut fp = FingerprintWriter::new(&mut buf);
        if let Err(err) = write(&mut fp) { return ready(Err(GalleryBackendError::Io(err))); }
        if self.fault("staging").is_some() { return ready(Err(GalleryBackendError::NotFound("staging".into()))); }
        let fingerprint = fp.finish();
        let mut guard = self.data.lock().unwrap();
        self.fire_before_commit(&mut guard);
        ready(Ok(StagedStoreWrite::Bytes(buf, fingerprint)))
    }
    fn folders(&self) -> Vec<StoreFolder> { self.folders.clone() }
    fn case_insensitive(&self) -> bool { self.case_insensitive }
    fn probe_cloud<'a>(&'a self, folder: &'a FolderId, rel: &'a str) -> GalleryFuture<'a, CloudState> { ready(self.cloud_of(folder, rel)) }

    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
        ready(self.data.lock().unwrap().get(folder).map_or(GalleryAccessState::Unreachable, |f| f.access.clone().unwrap_or(GalleryAccessState::Ready)))
    }

    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>> {
        if *self.unreachable_dir.lock().unwrap() == Some(rel_dir) { return ready(Err(GalleryBackendError::Unreachable("offline".into()))); }
        let guard = self.data.lock().unwrap();
        let Some(fd) = guard.get(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        let mut flat: Vec<(&str, bool, u64, u64)> = fd.dirs.iter().map(|d| (d.as_str(), true, 0, 0)).collect();
        flat.extend(fd.files.iter().map(|(p, f)| (p.as_str(), false, f.modified_ms, f.bytes.len() as u64)));
        let mut entries = flat_entries_in_dir(&flat, rel_dir);
        for e in entries.iter_mut().filter(|e| !e.is_dir) { e.cloud = self.cloud_of(folder, &join_rel(rel_dir, &e.name)); }
        ready(Ok(entries.into()))
    }

    fn open_read<'a>(&'a self, folder: &'a FolderId, rel: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        if self.fault(rel) == Some(Fault::Dark) { return ready(Err(GalleryBackendError::Unreachable("offline".into()))); }
        let guard = self.data.lock().unwrap();
        let Some(fd) = guard.get(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        if self.find_dir(fd, rel).is_some() { return ready(Err(GalleryBackendError::Io("Is a directory".into()))); }
        let Some(key) = self.find_file(fd, rel) else { return ready(Err(GalleryBackendError::NotFound(rel.to_owned()))) };
        ready(Ok(StoreRead::Bytes(fd.files[&key].bytes.clone())))
    }

    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let guard = self.data.lock().unwrap();
        let Some(fd) = guard.get(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        let Some(key) = self.find_file(fd, rel) else { return ready(Err(GalleryBackendError::NotFound(rel.to_owned()))) };
        let f = &fd.files[&key];
        ready(Ok(OpenedGalleryFile {
            name: split_rel(rel).1.to_owned(), uri: format!("mem://{}/{rel}", folder.0),
            local_path: None, bytes_data: Some(f.bytes.clone()), open_native: None,
            modified_ms: f.modified_ms, bytes: f.bytes.len() as u64,
        }))
    }

    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from: &'a str, to: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        let mut guard = self.data.lock().unwrap();
        self.fire_before_commit(&mut guard);
        let Some(fd) = guard.get_mut(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        if let Some(src_dir) = self.find_dir(fd, from) {
            let same_ci = self.case_insensitive && layer_ui::gallery::naming::names_collide(&src_dir, to);
            if !same_ci && (self.find_dir(fd, to).is_some() || self.find_file(fd, to).is_some()) {
                return ready(Err(GalleryBackendError::AlreadyExists(to.to_owned())));
            }
            fd.dirs.insert(to.to_owned());
            let prefix = format!("{src_dir}/");
            let moving_dirs: Vec<_> = fd.dirs.iter().filter(|d| d.starts_with(&prefix)).cloned().collect();
            for d in moving_dirs { fd.dirs.remove(&d); fd.dirs.insert(format!("{to}/{}", &d[prefix.len()..])); }
            let moving: Vec<_> = fd.files.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(k, v)| (k.clone(), v.clone())).collect();
            for (k, v) in moving {
                if self.fault(&k).is_some() { return ready(Err(GalleryBackendError::Io("The file is in use".into()))); }
                fd.files.remove(&k);
                fd.files.insert(format!("{to}/{}", &k[prefix.len()..]), v);
            }
            fd.dirs.remove(&src_dir);
            return ready(Ok(()));
        }
        let Some(src_key) = self.find_file(fd, from) else { return ready(Err(GalleryBackendError::NotFound(from.to_owned()))) };
        let same_ci = self.case_insensitive && layer_ui::gallery::naming::names_collide(&src_key, to);
        if !same_ci && (self.find_file(fd, to).is_some() || self.find_dir(fd, to).is_some()) {
            return ready(Err(GalleryBackendError::AlreadyExists(to.to_owned())));
        }
        if self.fault(from).is_some() { return ready(Err(GalleryBackendError::Io("The file is in use".into()))); }
        let file = fd.files.remove(&src_key).unwrap();
        Self::put_file_in(&mut guard, folder, to, file.bytes, file.modified_ms);
        ready(Ok(()))
    }

    fn remove<'a>(&'a self, folder: &'a FolderId, rel: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        let mut guard = self.data.lock().unwrap();
        let Some(fd) = guard.get_mut(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        if let Some(k) = self.find_file(fd, rel) {
            let fault = self.fault(rel);
            if fault == Some(Fault::GoesDark) { self.fail(rel, Fault::Dark); }
            if matches!(fault, None | Some(Fault::GoneAnyway)) { fd.files.remove(&k); }
            return ready(fault.map_or(Ok(()), |_| Err(GalleryBackendError::Io("The file is in use".into()))));
        }
        if let Some(d) = self.find_dir(fd, rel) {
            let prefix = format!("{d}/");
            let has_children = fd.files.keys().any(|k| k.starts_with(&prefix)) || fd.dirs.iter().any(|x| x.starts_with(&prefix));
            if has_children && !recursive { return ready(Err(GalleryBackendError::Io("Not empty".into()))); }
            fd.dirs.remove(&d);
            if recursive { fd.files.retain(|k, _| !k.starts_with(&prefix)); fd.dirs.retain(|x| !x.starts_with(&prefix)); }
            return ready(Ok(()));
        }
        ready(Err(GalleryBackendError::NotFound(rel.to_owned())))
    }

    fn trash_folder(&self, folder: &FolderId) -> Option<FolderId> { self.trash.clone().filter(|_| folder == &FolderId::primary()) }

    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        let mut guard = self.data.lock().unwrap();
        let Some(fd) = guard.get_mut(folder) else { return ready(Err(GalleryBackendError::Unreachable("missing".into()))) };
        fd.dirs.insert(rel.to_owned());
        ready(Ok(()))
    }
}

#[test]
fn policy_crud_stacks_trash_restore_and_move_to_primary() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
    let init = block(b.list(1_000)).unwrap();
    assert!(init.entries.is_empty() && init.folders.len() == 2);

    let pkg_a = sample_package_bytes([1200, 800], [200, 40, 20, 255]);
    let pkg_b = sample_package_bytes([640, 480], [20, 120, 220, 128]);
    let target_a = block(b.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    let saved_a = write_pkg(&b, &target_a, None, "Desktop", pkg_a).unwrap();
    assert_eq!(saved_a.name, "Harbour");
    assert!(saved_a.conflict_copy.is_none());

    let dup = block(b.duplicate_drawing(&saved_a.id, &FolderId::primary())).unwrap();
    assert_eq!(dup.entry.0, "Harbour 2.capy");
    let renamed = renames(b.rename_drawing(&dup, "Harbour Dawn")).unwrap();
    assert_eq!(renamed.entry.0, "Harbour Dawn.capy");

    let stacked = moves(b.move_to_stack(&[saved_a.id.clone(), renamed], &[], "Seascapes")).unwrap();
    assert_eq!((stacked[0].1.entry.0.as_str(), stacked[1].1.entry.0.as_str()), ("Seascapes/Harbour.capy", "Seascapes/Harbour Dawn.capy"));
    assert_eq!(moves(b.rename_stack(None, "Seascapes", "Ocean")).unwrap().len(), 2);
    assert!(b.store().has_dir(&FolderId::primary(), "Ocean") && !b.store().has_dir(&FolderId::primary(), "Seascapes"));

    let ocean_a = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Ocean/Harbour.capy").unwrap() };
    let ocean_b = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Ocean/Harbour Dawn.capy").unwrap() };
    assert_eq!(moves(b.unstack(std::slice::from_ref(&ocean_a))).unwrap()[0].1.entry.0, "Harbour.capy");
    let listed = block(b.list(2_000)).unwrap();
    let harbour = &listed.entries.iter().find(|e| e.drawing.name == "Harbour").unwrap().drawing;
    assert_eq!(block(b.read_thumbnail(&harbour.id, harbour.modified_ms, harbour.bytes, ThumbRead::WANTED)).unwrap().unwrap().0.canvas_size, Some([1200, 800]));

    let trashed = moves(b.move_to_trash(std::slice::from_ref(&ocean_b), 5_000)).unwrap();
    assert!(b.store().has_dir(&FolderId::primary(), "Ocean"));
    let t_item = block(b.list(6_000)).unwrap().entries.into_iter().find(|e| e.drawing.deleted_ms.is_some()).unwrap();
    assert_eq!((t_item.drawing.deleted_ms, t_item.drawing.original_stack.as_deref(), t_item.drawing.stack), (Some(5_000), Some("Ocean"), None));
    assert_eq!(moves(b.restore_from_trash(std::slice::from_ref(&trashed[0].1))).unwrap()[0].1.entry.0, "Ocean/Harbour Dawn.capy");

    let fb_id = block(b.create_unique_entry(&FolderId::fallback(), None, "Harbour")).unwrap();
    write_pkg(&b, &fb_id, None, "Desktop", pkg_b).unwrap();
    assert!(block(b.list(7_000)).unwrap().entries.iter().find(|e| e.drawing.id == fb_id).unwrap().drawing.on_this_device);

    let moved = moves(b.move_to_primary(std::slice::from_ref(&fb_id))).unwrap();
    assert_eq!((&moved[0].1.folder, moved[0].1.entry.0.as_str()), (&FolderId::primary(), "Harbour 2.capy"));
    let after = block(b.list(8_000)).unwrap();
    assert!(!after.entries.iter().any(|e| e.drawing.on_this_device));
    let me = after.entries.iter().find(|e| e.drawing.id == moved[0].1).unwrap();
    let thumb = block(b.read_thumbnail(&moved[0].1, me.drawing.modified_ms, me.drawing.bytes, ThumbRead::WANTED)).unwrap().unwrap().1.unwrap();
    assert_eq!((thumb.width, thumb.height, &thumb.rgba[..4]), (4, 4, &[10, 60, 110, 128][..]));
}

#[test]
fn a_folder_stays_listed_after_its_last_drawing_leaves_and_restore_recreates_a_deleted_folder() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let primary = FolderId::primary();
    let pkg = sample_package_bytes([320, 240], [200, 40, 20, 255]);
    let target = block(b.create_unique_entry(&primary, None, "Study")).unwrap();
    let saved = write_pkg(&b, &target, None, "Desktop", pkg).unwrap();
    let stacked = moves(b.move_to_stack(&[saved.id], &[], "Studies")).unwrap();

    let unstacked = moves(b.unstack(std::slice::from_ref(&stacked[0].1))).unwrap();
    assert!(b.store().has_dir(&primary, "Studies"));
    assert_eq!(block(b.list(1_000)).unwrap().subfolders, vec![(primary.clone(), "Studies".to_owned())]);

    let restacked = moves(b.move_to_stack(&unstacked.iter().map(|(_, to)| to.clone()).collect::<Vec<_>>(), &[], "Studies")).unwrap();
    let trashed = moves(b.move_to_trash(std::slice::from_ref(&restacked[0].1), 5_000)).unwrap();
    assert_eq!(block(b.list(2_000)).unwrap().subfolders, vec![(primary.clone(), "Studies".to_owned())]);

    block(b.delete_empty_folder(&primary, "Studies")).unwrap();
    assert!(!b.store().has_dir(&primary, "Studies"));
    let restored = moves(b.restore_from_trash(std::slice::from_ref(&trashed[0].1))).unwrap();
    assert_eq!(restored[0].1.entry.0, "Studies/Study.capy");
    assert!(b.store().has_dir(&primary, "Studies"));
}

#[test]
fn delete_empty_folder_removes_an_empty_folder_and_refuses_one_that_holds_a_file() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let primary = FolderId::primary();
    block(b.create_folder(&primary, None, "Empty")).unwrap();
    block(b.create_folder(&primary, None, "Holds")).unwrap();
    b.store().put_file(&primary, "Holds/notes.txt", b"keep".to_vec(), 10);

    block(b.delete_empty_folder(&primary, "Empty")).unwrap();
    assert!(!b.store().has_dir(&primary, "Empty"));

    assert!(block(b.delete_empty_folder(&primary, "Holds")).is_err());
    assert!(b.store().has_dir(&primary, "Holds"));
    assert_eq!(b.store().read_bytes(&primary, "Holds/notes.txt"), Some(b"keep".to_vec()));

    assert!(block(b.delete_empty_folder(&primary, "../escape")).is_err());
    block(b.delete_empty_folder(&primary, "Missing")).unwrap();
}

#[test]
fn delete_empty_folder_on_disk_refuses_a_folder_with_a_file_and_removes_an_empty_one() {
    let dir = temp_dir("delete-empty-folder");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    fs::create_dir_all(&primary).unwrap();
    let b = make_backend(&primary, None, &cache);
    block(b.create_folder(&FolderId::primary(), None, "Empty")).unwrap();
    block(b.create_folder(&FolderId::primary(), None, "Holds")).unwrap();
    fs::write(primary.join("Holds").join("notes.txt"), b"keep").unwrap();

    block(b.delete_empty_folder(&FolderId::primary(), "Empty")).unwrap();
    assert!(!primary.join("Empty").exists());
    assert!(block(b.delete_empty_folder(&FolderId::primary(), "Holds")).is_err());
    assert_eq!(fs::read(primary.join("Holds").join("notes.txt")).unwrap(), b"keep");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn delete_folders_tries_every_folder_and_reports_the_first_error_when_no_drawings_move() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let primary = FolderId::primary();
    for name in ["Holds", "EmptyA", "EmptyB"] {
        block(b.create_folder(&primary, None, name)).unwrap();
    }
    b.store().put_file(&primary, "Holds/notes.txt", b"keep".to_vec(), 10);

    let dirs = vec![
        (primary.clone(), "Holds".into()),
        (primary.clone(), "EmptyA".into()),
        (primary.clone(), "EmptyB".into()),
    ];
    let err = moves(b.delete_folders(&dirs, &[], 1_000)).unwrap_err();
    assert!(err.to_string().contains("Holds"), "expected first error for Holds, got {err}");
    assert!(b.store().has_dir(&primary, "Holds"));
    assert!(!b.store().has_dir(&primary, "EmptyA"));
    assert!(!b.store().has_dir(&primary, "EmptyB"));
}

#[test]
fn partial_gallery_batches_return_both_moved_files_and_the_later_error() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
    let (primary, fallback) = (FolderId::primary(), FolderId::fallback());
    let pkg = sample_package_bytes([64, 64], [10, 20, 30, 255]);
    b.store().put_file(&primary, "Nested/Holds/Page.capy", pkg.clone(), 1_000);
    b.store().put_file(&primary, "Nested/Holds/notes.txt", b"keep".to_vec(), 1_000);
    let page = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Nested/Holds/Page.capy").unwrap() };
    let dirs = vec![(primary.clone(), "Nested/Holds".into()), (primary.clone(), "Nested".into())];
    let deleted = block(b.delete_folders(&dirs, std::slice::from_ref(&page), 2_000));
    assert!(matches!(deleted.files.as_slice(), [(from, FileChange::Moved(_))] if *from == page));
    assert_eq!(deleted.error, Some(GalleryBackendError::HoldsOtherFiles("Holds".into())));
    assert!(b.store().has_dir(&primary, "Nested/Holds"));

    b.store().put_file(&primary, "A.capy", pkg.clone(), 1_000);
    let a = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("A.capy").unwrap() };
    let missing = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Missing.capy").unwrap() };
    let moved = block(b.move_to_stack(&[a, missing], &[], "Dest"));
    assert_eq!(answers(&moved), [format!("A.capy: moved to {}/Dest/A.capy", primary.0), "Missing.capy: failed".into()]);
    assert!(matches!(moved.first_error(), Some(GalleryBackendError::NotFound(_))));

    b.store().put_file(&primary, "Duo/A.capy", pkg.clone(), 1_000);
    b.store().put_file(&fallback, "Duo/B.capy", pkg, 1_000);
    b.store().put_file(&fallback, "Target", b"blocker".to_vec(), 1_000);
    let renamed = block(b.rename_stack(None, "Duo", "Target"));
    assert!(renamed.moved().len() == 1 && renamed.folders.is_empty() && renamed.error.is_some());
}

#[test]
fn delete_empty_folder_removes_system_files_but_keeps_folders_with_other_files_or_subdirs() {
    let dir = temp_dir("delete-empty-system-files");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    fs::create_dir_all(&primary).unwrap();
    let b = make_backend(&primary, None, &cache);
    for name in ["FinderOnly", "SidecarOnly", "Mixed", "DirNamedSystem"] {
        block(b.create_folder(&FolderId::primary(), None, name)).unwrap();
    }
    fs::write(primary.join("FinderOnly/.DS_Store"), b"finder").unwrap();
    fs::write(primary.join("FinderOnly/Thumbs.db"), b"win").unwrap();
    fs::write(primary.join("SidecarOnly/._notes.txt"), b"painter notes").unwrap();
    fs::write(primary.join("Mixed/.DS_Store"), b"finder").unwrap();
    fs::write(primary.join("Mixed/notes.txt"), b"keep").unwrap();
    fs::create_dir_all(primary.join("DirNamedSystem/.DS_Store")).unwrap();

    block(b.delete_empty_folder(&FolderId::primary(), "FinderOnly")).unwrap();
    assert!(!primary.join("FinderOnly").exists());

    assert!(block(b.delete_empty_folder(&FolderId::primary(), "SidecarOnly")).is_err());
    assert_eq!(fs::read(primary.join("SidecarOnly/._notes.txt")).unwrap(), b"painter notes");

    assert!(block(b.delete_empty_folder(&FolderId::primary(), "Mixed")).is_err());
    assert_eq!(fs::read(primary.join("Mixed/notes.txt")).unwrap(), b"keep");
    assert!(primary.join("Mixed/.DS_Store").exists());

    assert!(block(b.delete_empty_folder(&FolderId::primary(), "DirNamedSystem")).is_err());
    assert!(primary.join("DirNamedSystem/.DS_Store").is_dir());

    #[cfg(unix)]
    {
        for (folder, file, bytes) in [
            ("BackslashName", r"._notes\Thumbs.db", b"backslash" as &[u8]),
            ("LowercaseName", "thumbs.db", b"lowercase"),
        ] {
            block(b.create_folder(&FolderId::primary(), None, folder)).unwrap();
            let path = primary.join(folder).join(file);
            fs::write(&path, bytes).unwrap();
            assert!(block(b.delete_empty_folder(&FolderId::primary(), folder)).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_is_a_new_drawing_with_the_same_layers_and_pixels() {
    let cancel = AtomicBool::new(false);
    let open_bytes = |bytes: Vec<u8>| {
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        match layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap() {
            layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } => artwork,
            outcome => panic!("expected an editable drawing: {outcome:?}"),
        }
    };
    let package = |artwork: &layer_core::authored::Artwork| {
        let capture = Editor::new(Document::from_artwork(artwork.clone()).unwrap())
            .capture(1, Default::default())
            .unwrap();
        let mut out = Vec::new();
        PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut out, &cancel).unwrap();
        out
    };

    let bytes = sample_package_bytes([320, 200], [200, 40, 20, 255]);

    let mem = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let mem_target = block(mem.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    let mem_saved = write_pkg(&mem, &mem_target, None, "Web", bytes.clone()).unwrap();
    let mem_copy = block(mem.duplicate_drawing(&mem_saved.id, &FolderId::primary())).unwrap();
    let (mem_orig, mut mem_dup) = (
        open_bytes(mem.store().read_bytes(&FolderId::primary(), &mem_saved.id.entry.0).unwrap()),
        open_bytes(mem.store().read_bytes(&FolderId::primary(), &mem_copy.entry.0).unwrap()),
    );
    assert_ne!(mem_dup.id, mem_orig.id, "a duplicate is a new drawing");
    mem_dup.id = mem_orig.id;
    assert!(package(&mem_dup) == package(&mem_orig), "a duplicate keeps every layer and pixel");

    mem.store().put_file(&FolderId::primary(), "Corrupt.capy", b"not-a-package".to_vec(), 1_000);
    let corrupt_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Corrupt.capy").unwrap() };
    assert!(block(mem.duplicate_drawing(&corrupt_ref, &FolderId::primary())).is_err());
    assert!(mem.store().read_bytes(&FolderId::primary(), "Corrupt 2.capy").is_none());

    let dir = temp_dir("duplicate-identity");
    let native = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None },
            path: dir.join("primary"),
            access_override: None,
        }],
        ThumbnailCache::new(dir.join("cache")),
    );
    let target = block(native.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    let saved = write_pkg(&native, &target, None, "Desktop", bytes).unwrap();
    let copy = block(native.duplicate_drawing(&saved.id, &FolderId::primary())).unwrap();
    let (original, mut duplicate) = (
        open_bytes(fs::read(native.open_path(&saved.id).unwrap()).unwrap()),
        open_bytes(fs::read(native.open_path(&copy).unwrap()).unwrap()),
    );
    assert_ne!(duplicate.id, original.id, "a duplicate is a new drawing");
    duplicate.id = original.id;
    assert!(package(&duplicate) == package(&original), "a duplicate keeps every layer and pixel");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn policy_creates_conflict_copy_and_expires_old_trash() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let (v1, v2, v3) = (sample_package_bytes([800, 600], [10, 20, 30, 255]), sample_package_bytes([800, 600], [40, 50, 60, 255]), sample_package_bytes([800, 600], [70, 80, 90, 255]));
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
    let saved = write_pkg(&b, &id, None, "Linux", v1).unwrap();

    b.store().put_file(&FolderId::primary(), &id.entry.0, v2.clone(), 2_000);
    assert!(matches!(block(b.observe_file(&id, Some(saved.fingerprint.bytes + 1))), FileObservation::Present(fp) if fp != saved.fingerprint));
    let conflict = write_pkg(&b, &id, Some(&saved.fingerprint), "Linux", v3.clone()).unwrap();
    assert_eq!(conflict.conflict_copy.as_deref(), Some("Sketch (Linux)"));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &id.entry.0), Some(v2));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &conflict.id.entry.0), Some(v3));

    let trashed = moves(b.move_to_trash(std::slice::from_ref(&id), 1_000)).unwrap();
    assert_eq!(block(b.list(1_000 + GALLERY_TRASH_RETENTION_MS - 1)).unwrap().entries.len(), 2);
    assert_eq!(block(b.list(1_000 + GALLERY_TRASH_RETENTION_MS)).unwrap().entries.len(), 1);
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &trashed[0].1.entry.0), None);
}

#[test]
fn policy_never_opens_evicted_cloud_files_and_serves_cached_thumbnail() {
    let evicted = Arc::new(AtomicBool::new(false));
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let (ef, pc) = (Arc::clone(&evicted), Arc::clone(&probe_calls));
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false).with_cloud_probe(Arc::new(move |_, _| {
        pc.fetch_add(1, Ordering::Relaxed);
        if ef.load(Ordering::Acquire) { CloudState::Evicted } else { CloudState::Local }
    })));
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "CloudArt")).unwrap();
    write_pkg(&b, &id, None, "Desktop", sample_package_bytes([1024, 768], [250, 100, 50, 255])).unwrap();
    let first = block(b.list(100)).unwrap().entries.remove(0).drawing;
    assert_eq!(block(b.read_thumbnail(&id, first.modified_ms, first.bytes, ThumbRead::WANTED)).unwrap().unwrap().0.canvas_size, Some([1024, 768]));

    b.store().put_file(&FolderId::primary(), &id.entry.0, b"evicted-stub".to_vec(), 500);
    evicted.store(true, Ordering::Release);
    let second = block(b.list(200)).unwrap();
    assert_eq!((second.entries[0].drawing.cloud, second.entries[0].drawing.canvas_size), (CloudState::Evicted, Some([1024, 768])));
    assert!(block(b.read_thumbnail(&id, 999, 123, ThumbRead::WANTED)).unwrap().is_some());
    assert!(block(b.read_summary(&id)).is_err());
    assert!(probe_calls.load(Ordering::Relaxed) >= 2);
}

#[test]
fn listing_walks_folders_eight_deep_skips_hidden_and_package_folders_and_stamps_deep_changes() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let pkg = sample_package_bytes([64, 64], [12, 34, 56, 255]);
    let home = FolderId::primary();
    let levels: Vec<String> = (1..=9).map(|level| format!("L{level}")).collect();
    let eighth = levels[..8].join("/");
    let ninth = levels.join("/");
    for path in [
        "StackA/Visible.capy".to_owned(),
        "StackA/Faces/Eyes/Iris.capy".to_owned(),
        format!("{eighth}/Eighth.capy"),
        format!("{ninth}/Ninth.capy"),
        "Photos.photoslibrary/Inside.capy".to_owned(),
        "StackA/.cache/Hidden.capy".to_owned(),
    ] {
        b.store().put_file(&home, &path, pkg.clone(), 1_000);
    }
    let before = block(b.directory_stamp());
    let listed = block(b.list(1_000)).unwrap();
    let mut drawings: Vec<(String, String)> =
        listed.entries.iter().map(|e| (e.drawing.stack.clone().unwrap_or_default(), e.drawing.name.clone())).collect();
    drawings.sort();
    assert_eq!(
        drawings,
        [
            (eighth.clone(), "Eighth".to_owned()),
            ("StackA".to_owned(), "Visible".to_owned()),
            ("StackA/Faces/Eyes".to_owned(), "Iris".to_owned()),
        ]
    );
    let folders: BTreeSet<&str> = listed.subfolders.iter().map(|(_, path)| path.as_str()).collect();
    assert!(folders.contains("StackA/Faces") && folders.contains(eighth.as_str()), "{folders:?}");
    assert!(!folders.contains(ninth.as_str()) && !folders.iter().any(|path| path.contains(".photoslibrary") || path.contains(".cache")), "{folders:?}");

    b.store().put_file(&home, "StackA/Faces/Eyes/Pupil.capy", pkg, 2_000);
    assert_ne!(before, block(b.directory_stamp()));
}

#[test]
fn policy_trash_never_purges_unrecorded_or_unreadable_index_files_by_mtime_and_records_before_move() {
    let sixty_days = 60 * 24 * 60 * 60 * 1000;
    let old_ms = 1_000_000_u64;
    let now = old_ms + sixty_days;
    let pkg = sample_package_bytes([512, 512], [20, 40, 60, 255]);
    let old_rel = format!("{GALLERY_TRASH_DIR}/Old.capy");
    let meta_rel = format!("{GALLERY_TRASH_DIR}/{GALLERY_TRASH_META_FILE}");

    let no_idx = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    no_idx.store().put_file(&FolderId::primary(), &old_rel, pkg.clone(), old_ms);
    assert_eq!(block(no_idx.list(now)).unwrap().entries[0].drawing.deleted_ms, Some(now));
    assert_eq!(block(no_idx.list(now + 5_000)).unwrap().entries[0].drawing.deleted_ms, Some(now));
    assert!(block(no_idx.list(now + GALLERY_TRASH_RETENTION_MS)).unwrap().entries.is_empty());

    let corrupt = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    corrupt.store().put_file(&FolderId::primary(), &old_rel, pkg.clone(), old_ms);
    corrupt.store().put_file(&FolderId::primary(), &meta_rel, b"{bad".to_vec(), old_ms);
    assert_eq!(block(corrupt.list(now + sixty_days)).unwrap().entries.len(), 1);
    corrupt.store().put_file(&FolderId::primary(), "KeepMe.capy", pkg.clone(), now);
    let live = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("KeepMe.capy").unwrap() };
    assert!(moves(corrupt.move_to_trash(&[live], now)).is_err());
    assert!(corrupt.store().read_bytes(&FolderId::primary(), "KeepMe.capy").is_some());

    let blocked = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    blocked.store().put_dir(&FolderId::primary(), &meta_rel);
    blocked.store().put_file(&FolderId::primary(), "Keep.capy", pkg.clone(), now);
    let keep = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Keep.capy").unwrap() };
    assert!(moves(blocked.move_to_trash(&[keep], now)).is_err());
    assert!(blocked.store().read_bytes(&FolderId::primary(), "Keep.capy").is_some());

    let big = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    big.store().put_file(&FolderId::primary(), &old_rel, pkg, old_ms);
    big.store().put_file(&FolderId::primary(), &meta_rel, vec![b' '; 4 * 1024 * 1024 + 1], old_ms);
    assert_eq!(block(big.list(now)).unwrap().entries.len(), 1);
}

#[test]
fn policy_case_only_rename_respects_case_sensitivity_without_overwriting_distinct_variant() {
    let lower = sample_package_bytes([300, 200], [10, 20, 30, 255]);
    let upper = sample_package_bytes([400, 300], [200, 150, 100, 255]);
    let lower_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("cat.capy").unwrap() };

    let cs = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    cs.store().put_file(&FolderId::primary(), "cat.capy", lower.clone(), 1_000);
    cs.store().put_file(&FolderId::primary(), "Cat.capy", upper.clone(), 1_000);
    assert!(matches!(renames(cs.rename_drawing(&lower_ref, "Cat")), Err(GalleryBackendError::AlreadyExists(_))));
    assert_eq!(cs.store().read_bytes(&FolderId::primary(), "Cat.capy"), Some(upper));
    moves(cs.delete_permanently(&[GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Cat.capy").unwrap() }])).unwrap();
    assert_eq!(renames(cs.rename_drawing(&lower_ref, "Cat")).unwrap().entry.0, "Cat.capy");

    let ci = FolderGallery::with_memory_cache(MemoryStore::new(false, true));
    ci.store().put_file(&FolderId::primary(), "cat.capy", lower.clone(), 1_000);
    assert_eq!(renames(ci.rename_drawing(&lower_ref, "Cat")).unwrap().entry.0, "Cat.capy");
    assert_eq!(ci.store().read_bytes(&FolderId::primary(), "Cat.capy"), Some(lower));
}

#[test]
fn policy_concurrent_destination_never_gets_overwritten_on_move_duplicate_restore_import_or_conflict() {
    let external = temp_dir("mem-import");
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let keep = sample_package_bytes([256, 256], [250, 10, 10, 255]);
    let moving = sample_package_bytes([512, 512], [10, 250, 10, 255]);
    let race = |store: &MemoryStore, rel: &'static str, bytes: Vec<u8>| {
        store.inject_before_commit(Box::new(move |data| MemoryStore::put_file_in(data, &FolderId::primary(), rel, bytes, 1_500)));
    };

    b.store().put_dir(&FolderId::primary(), "Studies");
    b.store().put_file(&FolderId::primary(), "Harbour.capy", moving.clone(), 1_000);
    race(b.store(), "Studies/Harbour.capy", keep.clone());
    let moved = moves(b.move_to_stack(&[GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Harbour.capy").unwrap() }], &[], "Studies")).unwrap();
    assert_eq!(moved[0].1.entry.0, "Studies/Harbour 2.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Studies/Harbour.capy"), Some(keep.clone()));

    race(b.store(), "Harbour 2.capy", keep.clone());
    let unstacked = moves(b.unstack(std::slice::from_ref(&moved[0].1))).unwrap();
    assert_eq!(unstacked[0].1.entry.0, "Harbour 2 2.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Harbour 2.capy"), Some(keep.clone()));

    b.store().put_file(&FolderId::primary(), "Solo.capy", moving.clone(), 1_000);
    let solo = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Solo.capy").unwrap() };
    race(b.store(), "Solo 2.capy", keep.clone());
    let duplicated = block(b.duplicate_drawing(&solo, &FolderId::primary())).unwrap();
    assert_eq!(duplicated.entry.0, "Solo 3.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Solo 2.capy"), Some(keep.clone()));
    let solo_summary = block(b.read_summary(&solo)).unwrap();
    let dup_summary = block(b.read_summary(&duplicated)).unwrap();
    assert_eq!(dup_summary.canvas_size, Some([512, 512]));
    assert_ne!(dup_summary.document_id, solo_summary.document_id);

    let trashed = moves(b.move_to_trash(std::slice::from_ref(&solo), 10_000)).unwrap();
    race(b.store(), "Solo.capy", keep.clone());
    assert_eq!(moves(b.restore_from_trash(std::slice::from_ref(&trashed[0].1))).unwrap()[0].1.entry.0, "Solo 4.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Solo.capy"), Some(keep.clone()));

    let import_src = external.join("Imported.capy");
    fs::write(&import_src, &moving).unwrap();
    race(b.store(), "Imported.capy", keep.clone());
    assert_eq!(block(b.import_file(&FolderId::primary(), &import_src, "Imported", None)).unwrap().entry.0, "Imported 2.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Imported.capy"), Some(keep));

    let sketch = block(b.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
    let (v1, v2, v3, raced) = (
        sample_package_bytes([400, 400], [1, 2, 3, 255]), sample_package_bytes([400, 400], [4, 5, 6, 255]),
        sample_package_bytes([400, 400], [7, 8, 9, 255]), sample_package_bytes([400, 400], [99, 88, 77, 255]),
    );
    let saved = write_pkg(&b, &sketch, None, "Linux", v1).unwrap();
    b.store().put_file(&FolderId::primary(), &sketch.entry.0, v2.clone(), 2_000);
    race(b.store(), "Sketch (Linux).capy", raced.clone());
    let conflict = write_pkg(&b, &sketch, Some(&saved.fingerprint), "Linux", v3.clone()).unwrap();
    assert_eq!(conflict.conflict_copy.as_deref(), Some("Sketch (Linux) 2"));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &sketch.entry.0), Some(v2));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Sketch (Linux).capy"), Some(raced));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &conflict.id.entry.0), Some(v3));
    let _ = fs::remove_dir_all(&external);
}

#[test]
fn policy_two_writers_racing_after_observe_preserve_both_edits_via_conflict_copy() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let v1 = sample_package_bytes([400, 400], [10, 20, 30, 255]);
    let v_writer_b = sample_package_bytes([400, 400], [40, 200, 60, 255]);
    let v_writer_a = sample_package_bytes([400, 400], [220, 50, 40, 255]);

    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Shared")).unwrap();
    let initial = write_pkg(&b, &id, None, "Browser", v1).unwrap();

    let b_bytes = v_writer_b.clone();
    b.store().inject_before_commit(Box::new(move |data| {
        MemoryStore::put_file_in(data, &FolderId::primary(), "Shared.capy", b_bytes, 2_500);
    }));

    let outcome_a = write_pkg(&b, &id, Some(&initial.fingerprint), "Browser", v_writer_a.clone()).unwrap();
    assert_eq!(outcome_a.conflict_copy.as_deref(), Some("Shared (Browser)"));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Shared.capy"), Some(v_writer_b));
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &outcome_a.id.entry.0), Some(v_writer_a));
}

#[test]
fn policy_move_to_trash_treats_missing_trash_meta_as_empty_index() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let pkg = sample_package_bytes([512, 512], [80, 120, 200, 255]);
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Clean")).unwrap();
    write_pkg(&b, &id, None, "Browser", pkg.clone()).unwrap();
    b.store().put_dir(&FolderId::primary(), GALLERY_TRASH_DIR);
    let meta_rel = format!("{GALLERY_TRASH_DIR}/{GALLERY_TRASH_META_FILE}");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &meta_rel), None);

    let trashed = moves(b.move_to_trash(std::slice::from_ref(&id), 12_345)).unwrap();
    assert_eq!(trashed.len(), 1);
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &id.entry.0), None);
    assert_eq!(b.store().read_bytes(&FolderId::primary(), &trashed[0].1.entry.0), Some(pkg.clone()));
    assert!(b.store().read_bytes(&FolderId::primary(), &meta_rel).is_some());

    let restored = moves(b.restore_from_trash(std::slice::from_ref(&trashed[0].1))).unwrap();
    assert_eq!(restored[0].1.entry.0, "Clean.capy");
    assert_eq!(b.store().read_bytes(&FolderId::primary(), "Clean.capy"), Some(pkg));
}

#[test]
fn policy_blocked_or_unwritable_primary_never_writes_and_routes_duplicate_and_import_to_fallback() {
    let external = temp_dir("blocked-import");
    let b = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
    b.store().set_access(&FolderId::primary(), GalleryAccessState::Unreachable);
    let listed = block(b.list(1_000)).unwrap();
    assert_eq!((listed.folders[0].access.clone(), listed.folders[1].access.clone()), (GalleryAccessState::Unreachable, GalleryAccessState::Ready));
    assert!(block(b.create_unique_entry(&FolderId::primary(), None, "Nope")).is_err());

    let src = external.join("Imported.capy");
    fs::write(&src, sample_package_bytes([512, 512], [30, 140, 200, 255])).unwrap();
    let imp = block(b.import_file(&FolderId::fallback(), &src, "Imported", None)).unwrap();
    let dup = block(b.duplicate_drawing(&imp, &FolderId::fallback())).unwrap();
    assert_eq!((imp.folder, dup.folder), (FolderId::fallback(), FolderId::fallback()));
    assert!(b.store().is_empty_folder(&FolderId::primary()));
    assert!(block(b.list(2_000)).unwrap().entries.iter().all(|e| e.drawing.on_this_device));
    let _ = fs::remove_dir_all(&external);
}

#[test]
fn fs_store_smoke_atomic_write_rename_no_replace_empty_list_and_readonly() {
    let dir = temp_dir("fs-smoke");
    let (primary, fallback, cache) = (dir.join("primary"), dir.join("fallback"), dir.join("cache"));
    let b = NativeGalleryBackend::new(
        vec![
            GalleryFolderRoot { id: FolderId::primary(), role: FolderRole::Primary, kind: GalleryFolderKind::Documents { folder_name: None }, path: primary.clone(), access_override: None },
            GalleryFolderRoot { id: FolderId::fallback(), role: FolderRole::Fallback, kind: GalleryFolderKind::OnDevice, path: fallback, access_override: None },
        ],
        ThumbnailCache::new(cache.clone()),
    );
    assert_eq!(block(b.list(1_000)).unwrap().folders[0].access, GalleryAccessState::Ready);
    assert!(!primary.exists());

    let pkg = sample_package_bytes([800, 600], [100, 150, 200, 255]);
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    assert!(write_pkg(&b, &id, None, "Linux", pkg.clone()).unwrap().local_path.unwrap().is_file());

    let (lower, upper) = (primary.join("cat.capy"), primary.join("Cat.capy"));
    let other_pkg = sample_package_bytes([400, 300], [200, 100, 50, 255]);
    fs::write(&lower, &pkg).unwrap();
    let case_sensitive = match fs::OpenOptions::new().write(true).create_new(true).open(&upper) {
        Ok(mut file) => {
            file.write_all(&other_pkg).unwrap();
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(err) => panic!("case-sensitivity probe failed: {err}"),
    };
    let lower_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("cat.capy").unwrap() };
    if case_sensitive {
        assert!(matches!(renames(b.rename_drawing(&lower_ref, "Cat")), Err(GalleryBackendError::AlreadyExists(_))));
        assert_eq!(fs::read(&lower).unwrap(), pkg);
        assert_eq!(fs::read(&upper).unwrap(), other_pkg);
        fs::remove_file(&upper).unwrap();
    } else {
        let other = primary.join("other.capy");
        fs::write(&other, &other_pkg).unwrap();
        let other_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("other.capy").unwrap() };
        assert!(matches!(renames(b.rename_drawing(&other_ref, "Cat")), Err(GalleryBackendError::AlreadyExists(_))));
        assert_eq!(fs::read(&lower).unwrap(), pkg);
        assert_eq!(fs::read(&other).unwrap(), other_pkg);
        fs::remove_file(&other).unwrap();
    }
    let renamed = renames(b.rename_drawing(&lower_ref, "Cat")).unwrap();
    assert_eq!(renamed.entry.0, "Cat.capy");
    assert_eq!(fs::read(&upper).unwrap(), pkg);

    #[cfg(unix)]
    if Path::new("/usr").is_dir() && !layer_core::atomic_file::can_write_dir(Path::new("/usr")) {
        let ro = NativeGalleryBackend::new(
            vec![GalleryFolderRoot { id: FolderId::primary(), role: FolderRole::Primary, kind: GalleryFolderKind::Documents { folder_name: None }, path: PathBuf::from("/usr"), access_override: None }],
            ThumbnailCache::new(cache),
        );
        assert_eq!(block(ro.list(2_000)).unwrap().folders[0].access, GalleryAccessState::ReadOnly);
    }
    let _ = fs::remove_dir_all(&dir);
}

fn cache_ref(name: &str) -> GalleryRef {
    GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new(name).unwrap() }
}

fn cached_thumb_files(dir: &Path) -> Vec<(String, u64)> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.metadata().ok()?.len())))
        .filter(|(name, _)| name.ends_with(".thumb"))
        .collect();
    files.sort();
    files
}

fn small_thumb() -> ThumbImage {
    ThumbImage::png(Preview::from_rgba([16, 16], vec![255u8; 16 * 16 * 4].into()).unwrap().encoded().clone())
}

const SMALL_THUMB_META: ThumbMeta = ThumbMeta { canvas_size: Some([100, 100]), has_import_report: false, has_import_notes: false };

#[test]
fn a_thumbnail_read_often_survives_a_burst_of_new_thumbnails() {
    let dir = temp_dir("thumb-recency");
    let image = small_thumb();
    let photo = |n: usize| cache_ref(&format!("Photo {n}.jpg"));
    block(ThumbnailCache::new(dir.clone()).put(&photo(0), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    let entry = cached_thumb_files(&dir)[0].1;
    let cache = ThumbnailCache::with_limit(dir.clone(), entry * 3);
    for n in 1..12 {
        assert!(block(cache.get_exact(&photo(0), 1, 100)).is_some());
        block(cache.put(&photo(n), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    }
    let kept: Vec<usize> = (0..12).filter(|&n| block(cache.get_exact(&photo(n), 1, 100)).is_some()).collect();
    assert_eq!((kept, cached_thumb_files(&dir).len()), (vec![0, 10, 11], 3));
    block(cache.invalidate(&photo(0)));
    assert!(block(cache.get_exact(&photo(0), 1, 100)).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn moving_a_thumbnail_in_a_full_cache_keeps_every_other_entry() {
    let dir = temp_dir("thumb-carry-full");
    let image = small_thumb();
    let photo = |n: usize| cache_ref(&format!("Photo {n}.jpg"));
    block(ThumbnailCache::new(dir.clone()).put(&photo(0), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    let entry = cached_thumb_files(&dir)[0].1;
    let cache = ThumbnailCache::with_limit(dir.clone(), entry * 2);
    block(cache.put(&photo(1), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    block(cache.carry(&photo(0), &photo(2), false));
    let reopened = ThumbnailCache::with_limit(dir.clone(), entry * 2);
    let kept: Vec<usize> = (0..3).filter(|&n| block(reopened.get_exact(&photo(n), 1, 100)).is_some()).collect();
    assert_eq!((kept, cached_thumb_files(&dir).len()), (vec![1, 2], 2));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_thumbnail_cache_is_capped_by_bytes_not_by_entry_count() {
    let dir = temp_dir("thumb-bytes");
    let image = small_thumb();
    let photo = |n: usize| cache_ref(&format!("Photo {n}.jpg"));
    let unbounded = ThumbnailCache::new(dir.clone());
    for n in 0..2_100 {
        block(unbounded.put(&photo(n), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    }
    let files = cached_thumb_files(&dir);
    assert_eq!(files.len(), 2_100);
    let entry = files[0].1;
    let cap = entry * 500 + entry / 2;
    let capped = ThumbnailCache::with_limit(dir.clone(), cap);
    block(capped.put(&photo(2_100), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    let files = cached_thumb_files(&dir);
    assert_eq!((files.len(), files.iter().map(|(_, len)| len).sum::<u64>() <= cap), (500, true));
    assert!(block(capped.get_exact(&photo(2_100), 1, 100)).is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn thumbnail_puts_evict_from_the_index_without_listing_the_folder() {
    let dir = temp_dir("thumb-index");
    let image = small_thumb();
    let photo = |n: usize| cache_ref(&format!("Photo {n}.jpg"));
    block(ThumbnailCache::new(dir.clone()).put(&photo(0), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    let (first, entry) = cached_thumb_files(&dir)[0].clone();
    let cache = ThumbnailCache::with_limit(dir.clone(), entry * 2);
    assert!(block(cache.get_exact(&photo(0), 1, 100)).is_some());
    fs::copy(dir.join(&first), dir.join(format!("{:016x}_1_100.thumb", entry_cache_hash(&photo(1))))).unwrap();
    block(cache.put(&photo(2), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    assert_eq!(cached_thumb_files(&dir).len(), 3);
    assert!(block(cache.get_exact(&photo(1), 1, 100)).is_none());
    let reopened = ThumbnailCache::with_limit(dir.clone(), entry * 2);
    assert!(block(reopened.get_exact(&photo(1), 1, 100)).is_some());
    block(reopened.put(&photo(3), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    assert_eq!(cached_thumb_files(&dir).len(), 2);
    assert!(block(reopened.get_exact(&photo(3), 1, 100)).is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn opaque_photo_thumbnails_are_cached_as_jpeg_and_transparent_ones_stay_png() {
    let dir = temp_dir("thumb-jpeg");
    let cache = ThumbnailCache::new(dir.clone());
    let mut seed = 7u32;
    let mut grain = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 29) as u8
    };
    let photo: Vec<u8> = (0..512 * 384).flat_map(|i| [(i % 512 / 4) as u8 + grain(), (i / 512 / 2) as u8 + grain(), 120 + grain(), 255]).collect();
    let mut sticker = photo.clone();
    sticker[3] = 0;
    let [photo, sticker] = [photo, sticker].map(|pixels| Preview::from_rgba([512, 384], pixels.into()).unwrap());
    block(cache.put(&cache_ref("Photo.jpg"), 1, 100, ThumbMeta::default(), Some(&ThumbImage::compact(&photo)))).unwrap();
    block(cache.put(&cache_ref("Sticker.png"), 1, 100, ThumbMeta::default(), Some(&ThumbImage::compact(&sticker)))).unwrap();
    let path = |name: &str| dir.join(format!("{:016x}_1_100.thumb", entry_cache_hash(&cache_ref(name))));
    let (photo_file, sticker_file) = (fs::read(path("Photo.jpg")).unwrap(), fs::read(path("Sticker.png")).unwrap());
    assert_eq!((&photo_file[..4], &sticker_file[..4]), (&b"CTJ1"[..], &b"CTH2"[..]));
    assert!(photo_file.len() * 3 < photo.encoded().len());
    let decoded = block(cache.get_exact(&cache_ref("Photo.jpg"), 1, 100)).unwrap().image.unwrap().decode().unwrap();
    assert_eq!([decoded.width, decoded.height], [512, 384]);
    let error: u64 = decoded.rgba.iter().zip(photo.pixels().iter()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
    assert!(error < decoded.rgba.len() as u64 * 3, "mean error {}", error as f64 / decoded.rgba.len() as f64);
    fs::write(path("Photo.jpg"), &photo_file[..photo_file.len() / 2]).unwrap();
    assert!(block(cache.get_exact(&cache_ref("Photo.jpg"), 1, 100)).unwrap().image.unwrap().decode().is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn thumbnail_cache_reads_existing_on_disk_cth2_and_ctj1_entries_and_treats_corrupt_entries_as_misses() {
    let dir = temp_dir("thumb-compat-corrupt");
    let png_preview = Preview::from_rgba([24, 16], [40, 120, 220, 255].repeat(24 * 16).into()).unwrap();
    let jpeg_bytes = libjpeg_turbo_rs::Encoder::new(
        png_preview.pixels(),
        24,
        16,
        libjpeg_turbo_rs::PixelFormat::Rgbx,
    )
    .quality(90)
    .subsampling(libjpeg_turbo_rs::Subsampling::S420)
    .encode()
    .unwrap();

    let png_ref = cache_ref("Legacy.capy");
    let jpeg_ref = cache_ref("LegacyPhoto.jpg");
    let truncated_ref = cache_ref("Truncated.capy");
    let bad_magic_ref = cache_ref("BadMagic.capy");
    let oversized_ref = cache_ref("Oversized.capy");

    let file_path = |id: &GalleryRef| dir.join(format!("{:016x}_5000_2048.thumb", entry_cache_hash(id)));

    let mut raw_png = Vec::new();
    raw_png.extend_from_slice(b"CTH2");
    raw_png.extend_from_slice(&320u32.to_le_bytes());
    raw_png.extend_from_slice(&240u32.to_le_bytes());
    raw_png.push(0b11);
    raw_png.extend_from_slice(png_preview.encoded());
    fs::write(file_path(&png_ref), &raw_png).unwrap();

    let mut raw_jpeg = Vec::new();
    raw_jpeg.extend_from_slice(b"CTJ1");
    raw_jpeg.extend_from_slice(&512u32.to_le_bytes());
    raw_jpeg.extend_from_slice(&384u32.to_le_bytes());
    raw_jpeg.push(0);
    raw_jpeg.extend_from_slice(&jpeg_bytes);
    fs::write(file_path(&jpeg_ref), &raw_jpeg).unwrap();

    fs::write(file_path(&truncated_ref), b"CTH2\x01").unwrap();
    fs::write(file_path(&bad_magic_ref), b"XXXX\x01\x00\x00\x00\x01\x00\x00\x00\x00abc").unwrap();
    let mut oversized = raw_png.clone();
    oversized.resize(layer_core::package::preview::MAX_PREVIEW_BYTES + 64, 0);
    fs::write(file_path(&oversized_ref), &oversized).unwrap();

    let cache = ThumbnailCache::new(dir.clone());
    let png_hit = block(cache.get_exact(&png_ref, 5000, 2048)).expect("pre-existing CTH2 entry must load");
    assert_eq!(
        png_hit.meta,
        ThumbMeta { canvas_size: Some([320, 240]), has_import_report: true, has_import_notes: true }
    );
    let png_decoded = png_hit.image.unwrap().decode().unwrap();
    assert_eq!([png_decoded.width, png_decoded.height], [24, 16]);

    let jpeg_hit = block(cache.get_exact(&jpeg_ref, 5000, 2048)).expect("pre-existing CTJ1 entry must load");
    assert_eq!(jpeg_hit.meta.canvas_size, Some([512, 384]));
    let jpeg_decoded = jpeg_hit.image.unwrap().decode().unwrap();
    assert_eq!([jpeg_decoded.width, jpeg_decoded.height], [24, 16]);

    assert!(block(cache.get_exact(&truncated_ref, 5000, 2048)).is_none());
    assert!(block(cache.get_exact(&bad_magic_ref, 5000, 2048)).is_none());
    assert!(block(cache.get_exact(&oversized_ref, 5000, 2048)).is_none());
    assert!(!file_path(&truncated_ref).exists());
    assert!(!file_path(&bad_magic_ref).exists());
    assert!(!file_path(&oversized_ref).exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_thumb_store_survives_reload_enforces_lru_and_batches_recency_touches() {
    struct TrackingThumbStore {
        inner: MemoryThumbStore,
        touches: AtomicUsize,
        fail_writes: AtomicBool,
        forced_modified_ms: Mutex<Option<u64>>,
    }

    impl ThumbCacheStore for TrackingThumbStore {
        fn list(&self) -> GalleryFuture<'_, Result<Vec<StoredThumbEntry>, String>> {
            let forced = *self.forced_modified_ms.lock().unwrap();
            Box::pin(async move {
                let mut entries = self.inner.list().await?;
                if let Some(ms) = forced {
                    for entry in &mut entries {
                        entry.modified_ms = ms;
                    }
                }
                Ok(entries)
            })
        }

        fn read<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<Option<Vec<u8>>, String>> {
            self.inner.read(name)
        }

        fn write<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<u64, String>> {
            if self.fail_writes.load(Ordering::Relaxed) {
                return ready(Err("QuotaExceededError".into()));
            }
            let forced = *self.forced_modified_ms.lock().unwrap();
            Box::pin(async move {
                let ms = self.inner.write(name, bytes).await?;
                Ok(forced.unwrap_or(ms))
            })
        }

        fn remove<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
            self.inner.remove(name)
        }

        fn touch<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
            self.touches.fetch_add(1, Ordering::Relaxed);
            self.inner.touch(name)
        }
    }

    let thumb_store = Arc::new(TrackingThumbStore {
        inner: MemoryThumbStore::new(),
        touches: AtomicUsize::new(0),
        fail_writes: AtomicBool::new(false),
        forced_modified_ms: Mutex::new(None),
    });

    let backing = Arc::new(Mutex::new(BTreeMap::<String, MemFile>::new()));
    struct SharedMemoryStore {
        files: Arc<Mutex<BTreeMap<String, MemFile>>>,
        reads: Arc<AtomicUsize>,
    }

    impl SaveStore for SharedMemoryStore {
        fn existing_stems<'a>(&'a self, _: &'a FolderId, _: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
        fn commit_staged<'a>(&'a self, _: &'a FolderId, _: &'a str, _: Over<'a>, _: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
        fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
            Box::pin(default_observe_file(self, folder, rel_path, limit))
        }
    }

    impl GalleryStore for SharedMemoryStore {
        fn stage_write<'a>(&'a self, _: &'a FolderId, _: &'a str, _: bool, _: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
        fn folders(&self) -> Vec<StoreFolder> {
            vec![StoreFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::Browser,
                initial_access: GalleryAccessState::Ready,
            }]
        }
        fn case_insensitive(&self) -> bool { false }
        fn probe_access<'a>(&'a self, _: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
            ready(GalleryAccessState::Ready)
        }
        fn list<'a>(&'a self, _: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>> {
            if !rel_dir.is_empty() {
                return ready(Ok(Vec::new().into()));
            }
            let entries: Vec<_> = self.files.lock().unwrap().iter().map(|(name, file)| StoreEntry {
                name: name.clone(),
                is_dir: false,
                modified_ms: file.modified_ms,
                len: file.bytes.len() as u64,
                cloud: CloudState::Local,
                local_path: None,
                dir_stamp_ns: 0,
            }).collect();
            ready(Ok(entries.into()))
        }
        fn open_read<'a>(&'a self, _: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            let bytes = self.files.lock().unwrap().get(rel_path).map(|f| f.bytes.clone());
            ready(bytes.map(StoreRead::Bytes).ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned())))
        }
        fn open_gallery_file<'a>(&'a self, _: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            let file = self.files.lock().unwrap().get(rel_path).cloned();
            ready(file.map(|f| OpenedGalleryFile {
                name: rel_path.to_owned(),
                uri: format!("opfs://capy-gallery/{rel_path}"),
                local_path: None,
                bytes_data: Some(f.bytes.clone()),
                open_native: None,
                modified_ms: f.modified_ms,
                bytes: f.bytes.len() as u64,
            }).ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned())))
        }
        fn rename_no_replace<'a>(&'a self, _: &'a FolderId, _: &'a str, _: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
        fn remove<'a>(&'a self, _: &'a FolderId, _: &'a str, _: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
        fn mkdir<'a>(&'a self, _: &'a FolderId, _: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            ready(Err(GalleryBackendError::ReadOnly("readonly".into())))
        }
    }

    let pkg = sample_package_bytes([64, 48], [20, 90, 180, 255]);
    for i in 1..=60 {
        backing.lock().unwrap().insert(
            format!("Sketch {i:02}.capy"),
            MemFile { bytes: pkg.clone(), modified_ms: 10_000 + i as u64 },
        );
    }

    let reads = Arc::new(AtomicUsize::new(0));
    let first = FolderGallery::with_cache(
        SharedMemoryStore { files: Arc::clone(&backing), reads: Arc::clone(&reads) },
        ThumbnailCache::with_store(Arc::clone(&thumb_store) as Arc<dyn ThumbCacheStore>),
    );
    let cold = block(first.list(20_000)).unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 0);
    assert!(cold.entries.iter().all(|entry| entry.drawing.canvas_size.is_none()));
    for entry in &cold.entries {
        let (meta, decoded, _) = block(first.read_thumbnail(&entry.drawing.id, entry.drawing.modified_ms, entry.drawing.bytes, ThumbRead::WANTED))
            .unwrap()
            .unwrap();
        assert_eq!(meta.canvas_size, Some([64, 48]));
        assert_eq!(decoded.map(|d| [d.width, d.height]), Some([4, 4]));
    }
    assert_eq!(reads.load(Ordering::Relaxed), 60);
    drop(first);

    let reloaded = FolderGallery::with_cache(
        SharedMemoryStore { files: Arc::clone(&backing), reads: Arc::clone(&reads) },
        ThumbnailCache::with_store(Arc::clone(&thumb_store) as Arc<dyn ThumbCacheStore>),
    );
    let warm = block(reloaded.list(30_000)).unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 60, "reloaded listing must populate canvas sizes without reading .capy files");
    assert!(warm.entries.iter().all(|entry| entry.drawing.canvas_size == Some([64, 48])));
    for entry in &warm.entries {
        let (meta, decoded, _) = block(reloaded.read_thumbnail(&entry.drawing.id, entry.drawing.modified_ms, entry.drawing.bytes, ThumbRead::WANTED))
            .unwrap()
            .unwrap();
        assert_eq!(meta.canvas_size, Some([64, 48]));
        assert_eq!(decoded.map(|d| [d.width, d.height]), Some([4, 4]));
    }
    assert_eq!(reads.load(Ordering::Relaxed), 60, "reloaded thumbnail reads must hit the persistent cache with zero .capy reads");

    let stale_store = Arc::new(TrackingThumbStore {
        inner: MemoryThumbStore::new(),
        touches: AtomicUsize::new(0),
        fail_writes: AtomicBool::new(false),
        forced_modified_ms: Mutex::new(Some(1_000)),
    });
    let image = small_thumb();
    let photo = |n: usize| cache_ref(&format!("WebPhoto {n}.jpg"));
    let seed = ThumbnailCache::with_store(Arc::clone(&stale_store) as Arc<dyn ThumbCacheStore>);
    block(seed.put(&photo(0), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    let entry_len = block(stale_store.list()).unwrap()[0].len;

    let capped = ThumbnailCache::with_store_limit(Arc::clone(&stale_store) as Arc<dyn ThumbCacheStore>, entry_len * 2);
    assert!(block(capped.get_exact(&photo(0), 1, 100)).is_some());
    assert_eq!(stale_store.touches.load(Ordering::Relaxed), 1, "reading an entry older than the recency interval touches once");
    assert!(block(capped.get_exact(&photo(0), 1, 100)).is_some());
    assert_eq!(stale_store.touches.load(Ordering::Relaxed), 1, "immediate repeat reads must not touch again");

    *stale_store.forced_modified_ms.lock().unwrap() = None;
    block(capped.put(&photo(1), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    assert!(block(capped.get_exact(&photo(0), 1, 100)).is_some());
    block(capped.put(&photo(2), 1, 100, SMALL_THUMB_META, Some(&image))).unwrap();
    assert!(block(capped.get_exact(&photo(0), 1, 100)).is_some(), "hot entry survives LRU eviction");
    assert!(block(capped.get_exact(&photo(1), 1, 100)).is_none(), "oldest entry is evicted");
    assert!(block(capped.get_exact(&photo(2), 1, 100)).is_some());

    stale_store.fail_writes.store(true, Ordering::Relaxed);
    let quota_gallery = FolderGallery::with_cache(
        SharedMemoryStore { files: Arc::clone(&backing), reads: Arc::clone(&reads) },
        ThumbnailCache::with_store(Arc::clone(&stale_store) as Arc<dyn ThumbCacheStore>),
    );
    block(quota_gallery.put_thumbnail(&photo(0), 2, 200, SMALL_THUMB_META, Some(image), true));
    assert!(block(capped.get_exact(&photo(0), 1, 100)).is_none(), "a failed put invalidates stale cached versions without failing");

    let fill_store = Arc::new(TrackingThumbStore {
        inner: MemoryThumbStore::new(),
        touches: AtomicUsize::new(0),
        fail_writes: AtomicBool::new(false),
        forced_modified_ms: Mutex::new(None),
    });
    let fill_img = small_thumb();
    let fill_cache = ThumbnailCache::with_store_limit(Arc::clone(&fill_store) as Arc<dyn ThumbCacheStore>, entry_len * 2);
    assert_eq!(block(fill_cache.put_if_fits(&photo(10), 1, 100, SMALL_THUMB_META, Some(&fill_img))), ThumbCacheWrite::Stored);
    assert_eq!(block(fill_cache.put_if_fits(&photo(11), 1, 100, SMALL_THUMB_META, Some(&fill_img))), ThumbCacheWrite::Stored);
    assert_eq!(block(fill_cache.put_if_fits(&photo(12), 1, 100, SMALL_THUMB_META, Some(&fill_img))), ThumbCacheWrite::Full);
    assert!(fill_cache.has_exact(&photo(10), 1, 100));
    assert!(fill_cache.has_exact(&photo(11), 1, 100));
    assert!(!fill_cache.has_exact(&photo(12), 1, 100));
    assert_eq!(block(fill_cache.put_if_fits(&photo(10), 2, 100, SMALL_THUMB_META, Some(&fill_img))), ThumbCacheWrite::Stored);
    assert!(fill_cache.has_exact(&photo(10), 2, 100));
    assert!(!fill_cache.has_exact(&photo(10), 1, 100));
    assert!(fill_cache.has_exact(&photo(11), 1, 100));
    fill_store.fail_writes.store(true, Ordering::Relaxed);
    assert_eq!(block(fill_cache.put_if_fits(&photo(11), 2, 100, SMALL_THUMB_META, Some(&fill_img))), ThumbCacheWrite::Failed);
    assert!(fill_cache.has_exact(&photo(11), 1, 100));
}

#[test]
fn nested_uncreated_root_is_ready_before_first_import_and_after_creation() {
    let dir = temp_dir("nested-first-import");
    let profile_root = dir.join("fresh-profile");
    let gallery_root = profile_root.join("gallery");
    let external = dir.join("external");
    let cache = dir.join("cache");
    fs::create_dir_all(&external).unwrap();
    assert!(!profile_root.exists());
    assert!(!gallery_root.exists());

    let backend = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: gallery_root.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(cache.clone()),
    );

    let initial = block(backend.list(1_000)).unwrap();
    assert_eq!(initial.folders[0].access, GalleryAccessState::Ready);
    assert!(initial.entries.is_empty());

    let pkg_a = sample_package_bytes([96, 96], [220, 40, 40, 255]);
    let pkg_b = sample_package_bytes([96, 96], [40, 90, 220, 255]);
    let src_a = external.join("HeroPoster.capy");
    fs::write(&src_a, &pkg_a).unwrap();
    block(backend.import_file(&FolderId::primary(), &src_a, "HeroPoster", None)).unwrap();

    let mid = block(backend.list(2_000)).unwrap();
    assert_eq!(mid.folders[0].access, GalleryAccessState::Ready);
    assert_eq!(mid.entries.len(), 1);
    assert_eq!(mid.entries[0].drawing.name, "HeroPoster");

    let target_b = block(backend.create_unique_entry(&FolderId::primary(), None, "CleanStudy")).unwrap();
    write_pkg(&backend, &target_b, None, "Desktop", pkg_b).unwrap();

    let after = block(backend.list(3_000)).unwrap();
    assert_eq!(after.folders[0].access, GalleryAccessState::Ready);
    assert_eq!(after.entries.len(), 2);

    let file_blocker = dir.join("not-a-dir");
    fs::write(&file_blocker, b"file").unwrap();
    let blocked = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: file_blocker.join("nested").join("gallery"),
            access_override: None,
        }],
        ThumbnailCache::new(cache),
    );
    assert_eq!(block(blocked.list(4_000)).unwrap().folders[0].access, GalleryAccessState::Unreachable);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn policy_unicode_case_collisions_never_overwrite_across_save_duplicate_import_move_and_stack() {
    let dir = temp_dir("unicode-case");
    let external = dir.join("CAFÉ.capy");
    let bytes_a = sample_package_bytes([300, 200], [15, 30, 45, 255]);
    let bytes_b = sample_package_bytes([400, 300], [210, 120, 30, 255]);
    let bytes_c = sample_package_bytes([256, 256], [40, 180, 90, 255]);
    fs::write(&external, &bytes_b).unwrap();

    for case_insensitive in [false, true] {
        let b = FolderGallery::with_memory_cache(MemoryStore::new(false, case_insensitive));
        b.store().put_file(&FolderId::primary(), "café.capy", bytes_a.clone(), 1_000);
        let cafe_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("café.capy").unwrap() };

        let created = block(b.create_unique_entry(&FolderId::primary(), None, "CAFÉ")).unwrap();
        assert_eq!(created.entry.0, "CAFÉ 2.capy");
        write_pkg(&b, &created, None, "Desktop", bytes_c.clone()).unwrap();
        assert_eq!(b.store().read_bytes(&FolderId::primary(), "café.capy"), Some(bytes_a.clone()));

        let imported = block(b.import_file(&FolderId::primary(), &external, "CAFÉ", None)).unwrap();
        assert_eq!(imported.entry.0, "CAFÉ 3.capy");
        assert_eq!(b.store().read_bytes(&FolderId::primary(), "café.capy"), Some(bytes_a.clone()));

        let dup = block(b.duplicate_drawing(&cafe_ref, &FolderId::primary())).unwrap();
        assert_eq!(dup.entry.0, "café 4.capy");

        let renamed = renames(b.rename_drawing(&cafe_ref, "CAFÉ")).unwrap();
        assert_eq!(renamed.entry.0, "CAFÉ.capy");
        assert_eq!(b.store().read_bytes(&FolderId::primary(), "CAFÉ.capy"), Some(bytes_a.clone()));

        b.store().put_file(&FolderId::primary(), "Straße.capy", bytes_b.clone(), 1_500);
        let strasse_dup = block(b.create_unique_entry(&FolderId::primary(), None, "STRASSE")).unwrap();
        assert_eq!(strasse_dup.entry.0, "STRASSE 2.capy");

        b.store().put_file(&FolderId::primary(), "studies/One.capy", bytes_a.clone(), 1_000);
        b.store().put_file(&FolderId::primary(), "portraits/Two.capy", bytes_b.clone(), 1_000);
        assert!(matches!(moves(b.rename_stack(None, "portraits", "Studies")), Err(GalleryBackendError::AlreadyExists(_))));
        let one_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("studies/One.capy").unwrap() };
        let same_dir = moves(b.move_to_stack(std::slice::from_ref(&one_ref), &[], "Studies")).unwrap();
        if case_insensitive {
            assert_eq!(same_dir, vec![(one_ref.clone(), one_ref)]);
        } else {
            assert_eq!(same_dir[0].1.entry.0, "Studies/One.capy");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

fn make_backend(primary: &Path, fallback: Option<&Path>, cache: &Path) -> NativeGalleryBackend {
    let mut roots = vec![GalleryFolderRoot {
        id: FolderId::primary(),
        role: FolderRole::Primary,
        kind: GalleryFolderKind::Documents { folder_name: None },
        path: primary.to_path_buf(),
        access_override: None,
    }];
    if let Some(fb) = fallback {
        roots.push(GalleryFolderRoot {
            id: FolderId::fallback(),
            role: FolderRole::Fallback,
            kind: GalleryFolderKind::OnDevice,
            path: fb.to_path_buf(),
            access_override: None,
        });
    }
    NativeGalleryBackend::new(roots, ThumbnailCache::new(cache.to_path_buf()))
}

#[test]
fn listing_opens_no_drawing_and_its_thumbnail_read_supplies_the_canvas_size() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    write_pkg(&b, &id, None, "Desktop", sample_package_bytes([64, 48], [10, 60, 110, 255])).unwrap();
    let reads = || b.store().reads.load(Ordering::Relaxed);
    let before = reads();
    let listed = block(b.list(1_000)).unwrap().entries.remove(0).drawing;
    assert_eq!((reads(), listed.canvas_size), (before, None));

    let (meta, picture, _) = block(b.read_thumbnail(&id, listed.modified_ms, listed.bytes, ThumbRead::WANTED)).unwrap().unwrap();
    assert_eq!((reads(), meta.canvas_size, picture.map(|p| [p.width, p.height])), (before + 1, Some([64, 48]), Some([4, 4])));
    assert_eq!(block(b.list(2_000)).unwrap().entries[0].drawing.canvas_size, Some([64, 48]));
    assert_eq!(reads(), before + 1);
}

#[test]
fn listing_covers_jfif_and_misleading_content_with_zero_reads_cold_and_warm() {
    let store = MemoryStore::new(false, false).with_cloud_probe(Arc::new(|_, rel| {
        if rel == "Evicted.jfif" { CloudState::Evicted } else { CloudState::Local }
    }));
    let b = FolderGallery::with_memory_cache(store);
    let primary = FolderId::primary();
    let id = block(b.create_unique_entry(&primary, None, "Harbour")).unwrap();
    write_pkg(&b, &id, None, "Desktop", sample_package_bytes([64, 48], [10, 60, 110, 255])).unwrap();
    for (rel, bytes) in [
        ("Camera.jfif", b"not a jpeg at all".as_slice()),
        ("Evicted.jfif", b"\xFF\xD8\xFF\xE0\x00\x10JFIF"),
        ("Bitmap.dib", b"not a dib"),
        ("Render.exr", b"not an exr"),
        ("Disguised.abr", b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"),
        ("Disguised.txt", b"II*\x00\x08\x00\x00\x00"),
        (".Hidden.jfif", b"\xFF\xD8\xFF\xE0\x00\x10JFIF"),
    ] {
        b.store().put_file(&primary, rel, bytes.to_vec(), 1_000);
    }
    let reads = || b.store().reads.load(Ordering::Relaxed);
    let before = reads();
    let cold = block(b.list(1_000)).unwrap();
    assert_eq!(reads(), before, "cold listing must open, read or download nothing");
    assert_eq!(
        listed_importables(&cold),
        vec![("Bitmap.dib", None), ("Camera.jfif", None), ("Evicted.jfif", None), ("Render.exr", None)]
    );

    let listed = &cold.entries[0].drawing;
    assert!(block(b.read_thumbnail(&id, listed.modified_ms, listed.bytes, ThumbRead::WANTED)).unwrap().is_some());
    let camera = cold.importables.iter().find(|f| f.file_name() == "Camera.jfif").unwrap();
    block(b.put_thumbnail(&camera.id, camera.modified_ms, camera.bytes, ThumbMeta { canvas_size: Some([32, 24]), ..ThumbMeta::default() }, None, true));
    let after_warm = reads();
    let warm = block(b.list(2_000)).unwrap();
    assert_eq!(reads(), after_warm, "warm listing must open, read or download nothing");
    assert_eq!(warm.entries[0].drawing.canvas_size, Some([64, 48]));
    assert_eq!(warm.importables.iter().find(|f| f.file_name() == "Camera.jfif").unwrap().preview_size, Some([32, 24]));
    assert_eq!(warm.importables.iter().find(|f| f.file_name() == "Evicted.jfif").unwrap().cloud, CloudState::Evicted);
}

#[test]
fn moved_and_duplicated_drawings_keep_their_cached_picture_and_size() {
    let dir = temp_dir("carried-thumbnails");
    let evicted = Arc::new(AtomicBool::new(false));
    let flag = evicted.clone();
    let b = make_backend(&dir.join("primary"), None, &dir.join("cache")).with_cloud_probe(Arc::new(move |_, _| {
        if flag.load(Ordering::Acquire) { CloudState::Evicted } else { CloudState::Local }
    }));
    let id = block(b.create_unique_entry(&FolderId::primary(), None, "Harbour")).unwrap();
    write_pkg(&b, &id, None, "Desktop", sample_package_bytes([64, 48], [10, 60, 110, 255])).unwrap();
    let listed = block(b.list(1_000)).unwrap().entries.remove(0).drawing;
    assert!(block(b.read_thumbnail(&id, listed.modified_ms, listed.bytes, ThumbRead::WANTED)).unwrap().unwrap().1.is_some());
    evicted.store(true, Ordering::Release);
    let cached = |id: &GalleryRef| block(b.read_thumbnail(id, 0, 0, ThumbRead::WANTED)).unwrap().map(|(meta, picture, _)| (meta.canvas_size, picture.map(|p| [p.width, p.height])));
    let carried = Some((Some([64, 48]), Some([4, 4])));

    let renamed = renames(b.rename_drawing(&id, "Dawn")).unwrap();
    let stacked = moves(b.move_to_stack(std::slice::from_ref(&renamed), &[], "Sea")).unwrap().remove(0).1;
    let trashed = moves(b.move_to_trash(std::slice::from_ref(&stacked), 5_000)).unwrap().remove(0).1;
    assert_eq!((cached(&id), cached(&renamed), cached(&stacked), cached(&trashed)), (None, None, None, carried));
    let restored = moves(b.restore_from_trash(std::slice::from_ref(&trashed))).unwrap().remove(0).1;
    let copy = block(b.duplicate_drawing(&restored, &FolderId::primary())).unwrap();
    assert_eq!((cached(&trashed), cached(&restored), cached(&copy)), (None, carried, carried));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_published_import_keeps_its_picture_once_its_folder_stops_reading() {
    let dir = temp_dir("staged-import-thumbnail");
    let evicted = Arc::new(AtomicBool::new(false));
    let flag = evicted.clone();
    let b = make_backend(&dir.join("primary"), None, &dir.join("cache")).with_cloud_probe(Arc::new(move |_, _| {
        if flag.load(Ordering::Acquire) { CloudState::Evicted } else { CloudState::Local }
    }));
    let (mut staged, mut file) = StagedGalleryFile::create_in_dir(FolderId::primary(), None, &dir.join("staging")).unwrap();
    file.write_all(&sample_package_bytes([64, 48], [10, 60, 110, 255])).unwrap();
    staged.sync(&file).unwrap();
    let fingerprint = FingerprintWriter::new(std::io::sink()).finish();
    let saved = block(b.publish_staged_file(&mut staged, "Harbour", fingerprint, &mut || Ok(()))).unwrap();
    evicted.store(true, Ordering::Release);
    let (meta, picture, _) = block(b.read_thumbnail(&saved.id, saved.modified_ms, saved.bytes, ThumbRead::WANTED)).unwrap().unwrap();
    assert_eq!((meta.canvas_size, picture.map(|p| [p.width, p.height])), (Some([64, 48]), Some([4, 4])));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_backend_caches_import_flags_without_preview_across_cloud_eviction() {
    use layer_core::authored::{
        ImportDocumentExtras, ImportNoteRecord, ImportReportItem, ImportReportKind,
        ImportReportRecord, ImportStyleKind,
    };

    let dir = temp_dir("previewless-evicted-flags");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    let evicted = Arc::new(AtomicBool::new(false));
    let evicted_flag = evicted.clone();
    let backend = make_backend(&primary, None, &cache).with_cloud_probe(Arc::new(move |_, _| {
        if evicted_flag.load(Ordering::Acquire) {
            CloudState::Evicted
        } else {
            CloudState::Local
        }
    }));

    let mut document = Document::new(
        PortableId::random(),
        640,
        480,
        DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let layer_handle = document.working.occurrence.unwrap();
    let layer_id = document.artwork.occurrences.id(layer_handle).unwrap();
    document
        .artwork
        .import_reports
        .insert(
            PortableId::random(),
            ImportReportRecord {
                composition: document.artwork.root,
                source_name: "Previewless.psd".into(),
                items: vec![ImportReportItem {
                    kind: ImportReportKind::LayerStyle {
                        style: ImportStyleKind::DropShadow,
                    },
                    layer_name: Some("Layer 1".into()),
                    occurrence_id: Some(layer_id),
                    hidden: false,
                    fonts: Vec::new(),
                }],
                extras: ImportDocumentExtras::default(),
                has_saved_composite: false,
            },
        )
        .unwrap();
    document
        .artwork
        .import_notes
        .insert(
            PortableId::random(),
            ImportNoteRecord {
                occurrence: layer_handle,
                items: vec![ImportReportKind::LayerStyle {
                    style: ImportStyleKind::DropShadow,
                }],
            },
        )
        .unwrap();
    let capture = Editor::new(document).capture(1, Default::default()).unwrap();
    let cancel = AtomicBool::new(false);
    let prepared = PreparedPackage::prepare(&capture, None, &cancel).unwrap();
    let mut pkg = Vec::new();
    prepared.write(&mut pkg, &cancel).unwrap();

    let id = block(backend.create_unique_entry(&FolderId::primary(), None, "Previewless")).unwrap();
    let saved = write_pkg(&backend, &id, None, "Desktop", pkg).unwrap();

    let first_list = block(backend.list(100)).unwrap();
    assert_eq!(first_list.entries.len(), 1);
    assert_eq!(first_list.entries[0].drawing.canvas_size, None);
    let (meta, picture, _) = block(backend.read_thumbnail(&id, saved.modified_ms, saved.bytes, ThumbRead::WANTED)).unwrap().unwrap();
    assert_eq!((meta.canvas_size, meta.has_import_report, meta.has_import_notes, picture), (Some([640, 480]), true, true, None));

    fs::write(saved.local_path.as_ref().unwrap(), b"evicted-placeholder").unwrap();
    evicted.store(true, Ordering::Release);

    let second_list = block(backend.list(200)).unwrap();
    assert_eq!(second_list.entries[0].drawing.cloud, CloudState::Evicted);
    assert_eq!(second_list.entries[0].drawing.canvas_size, Some([640, 480]));
    assert!(second_list.entries[0].drawing.has_import_report);
    assert!(second_list.entries[0].drawing.has_import_notes);
    let placeholder = &second_list.entries[0].drawing;
    let (meta, picture, _) = block(backend.read_thumbnail(&id, placeholder.modified_ms, placeholder.bytes, ThumbRead::WANTED)).unwrap().unwrap();
    assert_eq!((meta.canvas_size, picture), (Some([640, 480]), None));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn staged_publish_reuses_same_file_on_collision_and_cleans_up_on_pre_rename_cancel() {
    let dir = temp_dir("staged-publish");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    let backend = make_backend(&primary, None, &cache);

    let payload = sample_package_bytes([64, 64], [10, 20, 30, 255]);
    let GalleryStageTarget { dir: stage_dir, stack } = block(backend.stage_dir(&FolderId::primary(), None)).unwrap();
    let stage_dir = stage_dir.expect("native backend stages in a directory");
    let (mut staged, file) = StagedGalleryFile::create_in_dir(FolderId::primary(), stack, &stage_dir).unwrap();
    let fp = {
        let mut fp_writer = FingerprintWriter::new(&file);
        fp_writer.write_all(&payload).unwrap();
        fp_writer.flush().unwrap();
        fp_writer.finish()
    };
    staged.sync(&file).unwrap();
    drop(file);
    let staged_path = staged.path().unwrap().to_path_buf();
    assert!(staged_path.exists());
    assert!(
        staged_path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
    );

    let mut raced = false;
    let saved = block(backend.publish_staged_file(&mut staged, "Collision", fp, &mut || {
        if !raced {
            raced = true;
            fs::write(primary.join("Collision.capy"), b"occupant").unwrap();
        }
        Ok(())
    }))
    .unwrap();
    assert_eq!(saved.name, "Collision 2");
    assert_eq!(fs::read(primary.join("Collision.capy")).unwrap(), b"occupant");
    assert_eq!(fs::read(saved.local_path.as_ref().unwrap()).unwrap(), payload);
    assert!(!staged_path.exists());

    let GalleryStageTarget { dir: stage_dir2, stack: stack2 } = block(backend.stage_dir(&FolderId::primary(), None)).unwrap();
    let (mut cancelled_staged, file2) =
        StagedGalleryFile::create_in_dir(FolderId::primary(), stack2, stage_dir2.as_deref().unwrap()).unwrap();
    let fp2 = {
        let mut fp_writer2 = FingerprintWriter::new(&file2);
        fp_writer2.write_all(&payload).unwrap();
        fp_writer2.flush().unwrap();
        fp_writer2.finish()
    };
    cancelled_staged.sync(&file2).unwrap();
    drop(file2);
    let cancelled_path = cancelled_staged.path().unwrap().to_path_buf();
    let err = block(backend.publish_staged_file(
        &mut cancelled_staged,
        "NeverPublished",
        fp2,
        &mut || Err(GalleryBackendError::Io("Cancelled".into())),
    ))
    .unwrap_err();
    drop(cancelled_staged);
    assert!(matches!(err, GalleryBackendError::Io(_)));
    assert!(!primary.join("NeverPublished.capy").exists());
    assert!(!cancelled_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn staged_publish_requires_sync_and_never_reopens_staged_file() {
    let dir = temp_dir("staged-sync-no-reopen");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    let backend = make_backend(&primary, None, &cache);
    let payload = sample_package_bytes([64, 64], [15, 25, 35, 255]);

    let GalleryStageTarget { dir: stage_dir, stack } = block(backend.stage_dir(&FolderId::primary(), None)).unwrap();
    let stage_dir = stage_dir.unwrap();
    let (mut unsynced, file) = StagedGalleryFile::create_in_dir(FolderId::primary(), stack.clone(), &stage_dir).unwrap();
    let fp = {
        let mut writer = FingerprintWriter::new(&file);
        writer.write_all(&payload).unwrap();
        writer.flush().unwrap();
        writer.finish()
    };
    drop(file);
    let unsynced_path = unsynced.path().unwrap().to_path_buf();
    let err = block(backend.publish_staged_file(&mut unsynced, "Unsynced", fp.clone(), &mut || Ok(()))).unwrap_err();
    drop(unsynced);
    assert!(matches!(err, GalleryBackendError::Invalid(_)));
    assert!(!primary.join("Unsynced.capy").exists());
    assert!(!unsynced_path.exists());

    let (mut synced, file) = StagedGalleryFile::create_in_dir(FolderId::primary(), stack, &stage_dir).unwrap();
    let fp = {
        let mut writer = FingerprintWriter::new(&file);
        writer.write_all(&payload).unwrap();
        writer.flush().unwrap();
        writer.finish()
    };
    synced.sync(&file).unwrap();
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(synced.path().unwrap(), fs::Permissions::from_mode(0o000)).unwrap();
    }
    let saved = block(backend.publish_staged_file(&mut synced, "SyncedNoReopen", fp, &mut || Ok(())))
        .expect("synced staged file must publish without reopening the staged path");
    let dest = saved.local_path.as_ref().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dest, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(saved.name, "SyncedNoReopen");
    assert_eq!(fs::read(dest).unwrap(), payload);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn is_cross_device_rejects_eexist_and_rename_collision_picks_next_name_without_copy() {
    #[cfg(unix)]
    {
        const UNIX_EEXIST: i32 = 17;
        const UNIX_EXDEV: i32 = 18;
        assert!(!super::native::is_cross_device(&std::io::Error::from_raw_os_error(UNIX_EEXIST)));
        assert!(super::native::is_cross_device(&std::io::Error::from_raw_os_error(UNIX_EXDEV)));
    }
    assert!(!super::native::is_cross_device(&std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exists",
    )));

    let dir = temp_dir("rename-eexist");
    let primary = dir.join("primary");
    let cache_dir = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    let backend = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: primary.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(cache_dir),
    );
    let bytes_a = sample_package_bytes([128, 128], [200, 40, 40, 255]);
    let bytes_b = sample_package_bytes([128, 128], [40, 200, 40, 255]);
    let src_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Src.capy").unwrap() };
    let dst_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Dst.capy").unwrap() };
    write_pkg(&backend, &src_ref, None, "Desktop", bytes_a.clone()).unwrap();
    write_pkg(&backend, &dst_ref, None, "Desktop", bytes_b.clone()).unwrap();

    let err = block(backend.store().rename_no_replace(&FolderId::primary(), "Src.capy", "Dst.capy")).unwrap_err();
    assert!(matches!(err, GalleryBackendError::AlreadyExists(_)));
    assert_eq!(fs::read(primary.join("Dst.capy")).unwrap(), bytes_b);
    assert_eq!(fs::read(primary.join("Src.capy")).unwrap(), bytes_a);
    assert!(
        fs::read_dir(&primary).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".capy-save")),
        "EEXIST collision must never create a copy-fallback temp file"
    );

    fs::create_dir_all(primary.join("Comics")).unwrap();
    fs::write(primary.join("Comics/Src.capy"), &bytes_b).unwrap();
    let moved = moves(backend.move_to_stack(std::slice::from_ref(&src_ref), &[], "Comics")).unwrap();
    assert_eq!(moved[0].1.entry.0, "Comics/Src 2.capy");
    assert_eq!(fs::read(primary.join("Comics/Src.capy")).unwrap(), bytes_b);
    assert_eq!(fs::read(primary.join("Comics/Src 2.capy")).unwrap(), bytes_a);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn added_folders_support_create_folder_cross_location_move_trash_restore_and_unavailable_state() {
    let dir = temp_dir("added-folders");
    let primary = dir.join("primary");
    let added_dir = dir.join("external").join("Comics");
    let cache_dir = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    fs::create_dir_all(&added_dir).unwrap();

    let backend = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: primary.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(cache_dir),
    );
    let added_id = FolderId("added-comics".into());
    backend.set_added_folders(&[layer_ui::SavedAddedFolder {
        id: added_id.clone(),
        label: "Comics".into(),
        place: Some("external".into()),
        token: added_dir.to_string_lossy().into_owned(),
    }]);
    assert!(backend.local_watch_roots().contains(&added_dir));

    let created_name = block(backend.create_folder(&added_id, None, "Issue 1")).unwrap();
    assert_eq!(created_name, "Issue 1");
    assert!(added_dir.join("Issue 1").is_dir());
    let listing = block(backend.list(1_000)).unwrap();
    assert!(listing.subfolders.contains(&(added_id.clone(), "Issue 1".into())));

    let bytes = sample_package_bytes([200, 150], [30, 90, 210, 255]);
    let src = block(backend.create_unique_entry(&FolderId::primary(), None, "Page")).unwrap();
    write_pkg(&backend, &src, None, "Desktop", bytes.clone()).unwrap();

    let moved = moves(backend.move_to_location(std::slice::from_ref(&src), &added_id, Some("Issue 1"))).unwrap();
    assert_eq!(moved[0].1.folder, added_id);
    assert_eq!(moved[0].1.entry.0, "Issue 1/Page.capy");
    assert!(!primary.join("Page.capy").exists());
    assert_eq!(fs::read(added_dir.join("Issue 1/Page.capy")).unwrap(), bytes);

    let trashed = moves(backend.move_to_trash(std::slice::from_ref(&moved[0].1), 2_000)).unwrap();
    assert_eq!(trashed[0].1.folder, added_id);
    let restored = moves(backend.restore_from_trash(std::slice::from_ref(&trashed[0].1))).unwrap();
    assert_eq!(restored[0].1.folder, added_id);
    assert_eq!(restored[0].1.entry.0, "Issue 1/Page.capy");

    fs::remove_dir_all(&added_dir).unwrap();
    let missing_listing = block(backend.list(3_000)).unwrap();
    let folder = missing_listing.folders.iter().find(|f| f.id == added_id).expect("unavailable added folder remains listed");
    assert_eq!(folder.access, GalleryAccessState::Unreachable);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rename_stack_scopes_to_location_and_leaves_added_folders_untouched() {
    let dir = temp_dir("rename-stack-scope");
    let primary = dir.join("primary");
    let added_a = dir.join("added-a");
    let added_b = dir.join("added-b");
    let cache_dir = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    fs::create_dir_all(&added_a).unwrap();
    fs::create_dir_all(&added_b).unwrap();
    let backend = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: primary.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(cache_dir),
    );
    let added_a_id = FolderId("added-a".into());
    let added_b_id = FolderId("added-b".into());
    backend.set_added_folders(&[
        layer_ui::SavedAddedFolder {
            id: added_a_id.clone(),
            label: "Client A".into(),
            place: None,
            token: added_a.to_string_lossy().into_owned(),
        },
        layer_ui::SavedAddedFolder {
            id: added_b_id.clone(),
            label: "Client B".into(),
            place: None,
            token: added_b.to_string_lossy().into_owned(),
        },
    ]);

    let bytes = sample_package_bytes([128, 128], [40, 120, 200, 255]);
    let p_ref = block(backend.create_unique_entry(&FolderId::primary(), Some("Studies"), "One")).unwrap();
    write_pkg(&backend, &p_ref, None, "Desktop", bytes.clone()).unwrap();
    let a_ref = block(backend.create_unique_entry(&added_a_id, Some("Studies"), "Two")).unwrap();
    write_pkg(&backend, &a_ref, None, "Desktop", bytes.clone()).unwrap();
    let a_other = block(backend.create_unique_entry(&added_a_id, Some("Drafts"), "Three")).unwrap();
    write_pkg(&backend, &a_other, None, "Desktop", bytes.clone()).unwrap();
    let b_ref = block(backend.create_unique_entry(&added_b_id, Some("Drafts"), "Four")).unwrap();
    write_pkg(&backend, &b_ref, None, "Desktop", bytes).unwrap();

    let renamed_primary = moves(backend.rename_stack(None, "Studies", "Finished")).unwrap();
    assert_eq!(renamed_primary.len(), 1);
    assert_eq!(renamed_primary[0].1.folder, FolderId::primary());
    assert!(primary.join("Finished/One.capy").is_file());
    assert!(!primary.join("Studies").exists());
    assert!(added_a.join("Studies/Two.capy").is_file());

    let err = moves(backend.rename_stack(Some(&added_a_id), "Drafts", "Studies")).unwrap_err();
    assert!(matches!(err, GalleryBackendError::AlreadyExists(_)));

    let renamed_b = moves(backend.rename_stack(Some(&added_b_id), "Drafts", "Studies")).unwrap();
    assert_eq!(renamed_b.len(), 1);
    assert_eq!(renamed_b[0].1.folder, added_b_id);
    assert!(added_b.join("Studies/Four.capy").is_file());
    assert!(added_a.join("Drafts/Three.capy").is_file());

    let _ = fs::remove_dir_all(&dir);
}

fn listed_importables(listing: &GalleryListing) -> Vec<(&str, Option<&str>)> {
    let mut names: Vec<_> = listing.importables.iter().map(|file| (file.id.entry.0.as_str(), file.stack.as_deref())).collect();
    names.sort();
    names
}

#[test]
fn the_memory_thumbnail_cache_limits_payload_bytes_without_hiding_files() {
    let backend = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let thumbnail = ThumbImage::png(vec![0; 1 << 20].into());
    for index in 0..20 {
        let id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId(format!("{index}.png")) };
        backend.store().put_file(&id.folder, &id.entry.0, vec![1], 100);
        block(backend.put_thumbnail(&id, 100, 1, ThumbMeta { canvas_size: Some([512, 512]), ..ThumbMeta::default() }, Some(thumbnail.clone()), true));
    }
    let files = block(backend.list(100)).unwrap().importables;
    assert_eq!(files.len(), 20);
    assert_eq!(files.iter().filter(|file| file.preview_size.is_some()).count(), 15);
}

#[test]
fn image_thumbnails_decode_once_into_the_thumbnail_cache_and_corrupt_images_have_none() {
    let primary = temp_dir("image-thumbs-primary");
    let cache = temp_dir("image-thumbs-cache");
    let backend = make_backend(&primary, None, &cache);
    let pixels: Vec<u8> = (0..512 * 256).flat_map(|i| [(i % 512 / 2) as u8, 90, 40, 255]).collect();
    fs::write(primary.join("Sky.png"), Preview::from_rgba([512, 256], pixels.into()).unwrap().encoded().as_ref()).unwrap();
    fs::write(primary.join("Broken.png"), b"\x89PNG\r\n\x1a\nnot a picture").unwrap();
    let listing = block(backend.list(1_000)).unwrap();
    let listed = |listing: &GalleryListing, name: &str| listing.importables.iter().find(|file| file.file_name() == name).cloned().unwrap();
    let (sky, broken) = (listed(&listing, "Sky.png"), listed(&listing, "Broken.png"));
    assert_eq!(sky.preview_size, None);

    let source = |file: &GalleryImportable| block(backend.read_image_source(&file.id, file.modified_ms, file.bytes)).unwrap();
    let preview = source(&sky).decode(crate::photo_reader::local_preview, None).unwrap();
    assert_eq!(preview.size(), [512, 256]);
    assert!(preview.pixels()[1].abs_diff(90) <= 1 && preview.pixels()[3] == 255);
    assert!(source(&broken).decode(crate::photo_reader::local_preview, None).is_none());
    assert_eq!(listed(&block(backend.list(2_000)).unwrap(), "Sky.png").preview_size, None);

    block(backend.put_thumbnail(&sky.id, sky.modified_ms, sky.bytes, ThumbMeta { canvas_size: Some(preview.size()), ..ThumbMeta::default() }, Some(ThumbImage::compact(&preview)), true));
    assert_eq!(listed(&block(backend.list(3_000)).unwrap(), "Sky.png").preview_size, Some([512, 256]));
    let ImageThumbSource::Cached(cached) = source(&sky) else { panic!("the decoded thumbnail is served from the cache") };
    assert_eq!([cached.width, cached.height], [512, 256]);
    assert_eq!(fs::read(primary.join("Broken.png")).unwrap(), b"\x89PNG\r\n\x1a\nnot a picture");
    let _ = fs::remove_dir_all(&primary);
    let _ = fs::remove_dir_all(&cache);
}

#[test]
fn every_openable_image_format_gets_a_tile_preview_even_past_the_thumbnail_pixel_budget() {
    use layer_color::photo::{DeliveryMetadata, JpegEncodeOptions};
    use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceChannels, SourceInterpretation}};
    let primary = temp_dir("image-formats-primary");
    let cache = temp_dir("image-formats-cache");
    let backend = make_backend(&primary, None, &cache);
    let rgba = SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: false };
    let rgb = SourceInterpretation { channels: SourceChannels::Rgb, ..rgba.clone() };
    let metadata = DeliveryMetadata::default();
    let paint = |channels: usize| move |_: u32, row: &mut [u8]| {
        row.chunks_exact_mut(channels).for_each(|pixel| pixel.copy_from_slice(&[200, 90, 40, 255][..channels]));
        Ok(())
    };
    let (large, small) = ([3200, 3000], [48, 32]);
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut png = Vec::new();
    layer_color::photo::write_png_rows(&mut png, large, &rgba, &metadata, |_, row| {
        for pixel in row.as_chunks_mut::<4>().0 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *pixel = [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 255];
        }
        Ok(())
    }).unwrap();
    let mut jpeg = Vec::new();
    layer_color::photo::write_jpeg_rows(&mut jpeg, large, &rgb, &metadata, JpegEncodeOptions { quality: 90, codec_bytes: 256 << 20 }, paint(3)).unwrap();
    let mut tiff = std::io::Cursor::new(Vec::new());
    layer_color::photo::write_tiff_rows(&mut tiff, small, &rgba, &metadata, paint(4)).unwrap();
    let mut webp = Vec::new();
    layer_color::photo::write_webp_rows(&mut webp, small, &rgba, &metadata, 16 << 20, paint(4)).unwrap();
    let mut exr = std::io::Cursor::new(Vec::new());
    layer_color::photo::write_exr_rows(&mut exr, small, RgbSpace::Srgb, None, |_, row| {
        row.fill([0.58, 0.1, 0.02, 1.0]);
        Ok(())
    }).unwrap();
    let mut bmp = b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x02\0\0\0\x01\0\x18\0\0\0\0\0\x10\0\0\0".to_vec();
    bmp.extend_from_slice(&[0; 16]);
    bmp.extend_from_slice(&[[40, 90, 200, 40, 90, 200, 0, 0]; 2].concat());
    let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\xc8\x5a\x28\0\0\0".to_vec();
    gif.extend_from_slice(b",\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;");
    let mut tga = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 24, 0x20];
    tga.extend_from_slice(&[[40, 90, 200]; 4].concat());
    let files = [
        ("Noise.png", &png[..], None),
        ("Large.jpg", &jpeg[..], Some([512, 480])),
        ("Large.jfif", &jpeg[..], Some([512, 480])),
        ("Small.tif", &tiff.get_ref()[..], Some(small)),
        ("Small.webp", &webp[..], Some(small)),
        ("Small.exr", &exr.get_ref()[..], Some(small)),
        ("Small.bmp", &bmp[..], Some([2, 2])),
        ("Small.gif", &gif[..], Some([1, 1])),
        ("Small.tga", &tga[..], Some([2, 2])),
        ("Small.avif", &include_bytes!("../../../layer-color/tests/fixtures/avif/p3-12bit-icc.avif")[..], None),
        ("Small.heic", &include_bytes!("../../../layer-color/tests/fixtures/heif/flat-red-8bit.heic")[..], None),
    ];
    for (name, bytes, _) in &files {
        fs::write(primary.join(name), bytes).unwrap();
    }
    let listing = block(backend.list(1_000)).unwrap();
    for (name, _, size) in files {
        let file = listing.importables.iter().find(|file| file.file_name() == name).unwrap_or_else(|| panic!("{name} is listed"));
        let preview = block(backend.read_image_source(&file.id, file.modified_ms, file.bytes)).unwrap()
            .decode(crate::photo_reader::local_preview, None).unwrap_or_else(|| panic!("{name} has a tile preview"));
        assert!(preview.size().iter().all(|side| (1..=512).contains(side)), "{name}: {:?}", preview.size());
        assert!(name != "Noise.png" || preview.size() == [512, 480]);
        if let Some(size) = size {
            assert_eq!(preview.size(), size, "{name}");
            assert!(preview.pixels()[..3].iter().zip([200, 90, 40]).all(|(&got, want)| got.abs_diff(want) <= 3), "{name}: {:?}", &preview.pixels()[..4]);
        }
    }
    let _ = fs::remove_dir_all(&primary);
    let _ = fs::remove_dir_all(&cache);
}

#[test]
fn large_photos_use_embedded_jpegs_and_a_bad_preview_falls_back_to_the_original() {
    use libjpeg_turbo_rs::{Encoder, PixelFormat};
    use psd_format::{ImageResource, PsdBuilder, Version, resources::{Thumbnail, ids}};
    let primary = temp_dir("embedded-thumbs");
    let cache = temp_dir("embedded-cache");
    let backend = make_backend(&primary, None, &cache);
    let small = Encoder::new(&[210, 40, 90].repeat(16 * 8), 16, 8, PixelFormat::Rgb).encode().unwrap();
    let photo = |thumb: &[u8]| {
        let mut exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x1a\0\0\0".to_vec();
        exif.extend_from_slice(b"\x02\0\x01\x02\x04\0\x01\0\0\0\x38\0\0\0\x02\x02\x04\0\x01\0\0\0");
        exif.extend_from_slice(&(thumb.len() as u32).to_le_bytes());
        exif.extend_from_slice(&[0; 4]);
        exif.extend_from_slice(thumb);
        Encoder::new(&[30, 90, 160].repeat(48 * 32), 48, 32, PixelFormat::Rgb).exif_data(&exif).encode().unwrap()
    };
    let layered = |version| PsdBuilder::new(48, 32).version(version)
        .resource(ImageResource::new(ids::THUMBNAIL, Thumbnail::jfif_bytes(16, 8, &small).unwrap()))
        .to_bytes().unwrap();
    for (name, bytes) in [("Big.jpg", photo(&small)), ("Big.psd", layered(Version::Psd)), ("Big.psb", layered(Version::Psb))] {
        let mut file = fs::File::create(primary.join(name)).unwrap();
        file.write_all(&bytes).unwrap();
        file.set_len(65 << 20).unwrap();
    }
    fs::write(primary.join("Fallback.jpg"), photo(&small[..12])).unwrap();
    let listing = block(backend.list(1_000)).unwrap();
    assert_eq!(listing.importables.len(), 4);
    for file in listing.importables {
        let preview = block(backend.read_image_source(&file.id, file.modified_ms, file.bytes)).unwrap()
            .decode(crate::photo_reader::local_preview, None).unwrap_or_else(|| panic!("{}", file.file_name()));
        let expected = match file.file_name() {
            "Big.jpg" => [8, 16],
            "Fallback.jpg" => [32, 48],
            _ => [16, 8],
        };
        assert_eq!(preview.size(), expected, "{}", file.file_name());
    }
    let _ = fs::remove_dir_all(primary);
    let _ = fs::remove_dir_all(cache);
}

#[test]
fn clip_thumbnails_come_from_the_embedded_preview_of_large_files_and_large_canvases() {
    use std::io::{Seek, SeekFrom, Write};
    let primary = temp_dir("clip-thumbs-primary");
    let cache = temp_dir("clip-thumbs-cache");
    let backend = make_backend(&primary, None, &cache);
    let sample = layer_psd::clip::test_clip_sample();
    let head_end = 40 + u64::from_be_bytes(sample[32..40].try_into().unwrap()) as usize;
    let padding = 256u64 << 20;
    let mut big = fs::File::create(primary.join("Big.clip")).unwrap();
    big.write_all(&sample[..head_end]).unwrap();
    big.write_all(b"CHNKExta").unwrap();
    big.write_all(&padding.to_be_bytes()).unwrap();
    big.seek(SeekFrom::Current(padding as i64)).unwrap();
    big.write_all(&sample[head_end..]).unwrap();
    drop(big);
    fs::write(primary.join("Wide.clip"), layer_psd::clip::test_clip_sample_with_canvas(12_000, 12_000)).unwrap();
    let listing = block(backend.list(1_000)).unwrap();
    for name in ["Big.clip", "Wide.clip"] {
        let file = listing.importables.iter().find(|file| file.file_name() == name).unwrap();
        let preview = block(backend.read_image_source(&file.id, file.modified_ms, file.bytes)).unwrap().decode(crate::photo_reader::local_preview, None).expect(name);
        assert_eq!(preview.size(), [16, 16], "{name}");
        assert!(preview.pixels()[..4].iter().zip([30, 140, 220, 255]).all(|(&got, want)| got.abs_diff(want) <= 1), "{name}: {:?}", &preview.pixels()[..4]);
    }
    assert!(fs::metadata(primary.join("Big.clip")).unwrap().len() > padding);
    let _ = fs::remove_dir_all(&primary);
    let _ = fs::remove_dir_all(&cache);
}

#[test]
fn native_backend_lists_importable_files_beside_drawings_and_hides_other_files() {
    let primary = temp_dir("importables-primary");
    let cache = temp_dir("importables-cache");
    let backend = make_backend(&primary, None, &cache);
    let real = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Real.capy").unwrap() };
    write_pkg(&backend, &real, None, "Desk", sample_package_bytes([64, 48], [1, 2, 3, 255])).unwrap();
    fs::create_dir_all(primary.join("Studies")).unwrap();
    for (rel, bytes) in [
        ("Harbour.psd", b"8BPS".as_slice()),
        ("Sky.JPG", b"\xFF\xD8\xFF"),
        ("Camera.jfif", b"not a jpeg"),
        ("Sketch.clip", b"CSFCHUNK"),
        ("Studies/Leaf.png", b"\x89PNG\r\n\x1a\n"),
        ("notes.txt", b"words"),
        ("Pencils.brushset", b"PK\x03\x04"),
        ("Disguised.abr", b"\x89PNG\r\n\x1a\n"),
        ("Studies/readme.md", b"words"),
        (".hidden.png", b"\x89PNG\r\n\x1a\n"),
        ("._Sky.JPG", b"resource fork"),
    ] {
        fs::write(primary.join(rel), bytes).unwrap();
    }
    #[cfg(windows)]
    let folder = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(&primary)
    };
    #[cfg(not(windows))]
    let folder = fs::File::open(&primary);
    folder.unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)).unwrap();
    let before = block(backend.directory_stamp());
    let listing = block(backend.list(1_000)).unwrap();
    assert_eq!(listing.dir_stamp, before, "polling an unchanged photo folder must not invalidate the gallery");
    assert_eq!(
        listed_importables(&listing),
        vec![("Camera.jfif", None), ("Harbour.psd", None), ("Sketch.clip", None), ("Sky.JPG", None), ("Studies/Leaf.png", Some("Studies"))]
    );
    assert_eq!(listing.entries.iter().map(|entry| entry.drawing.name.as_str()).collect::<Vec<_>>(), vec!["Real"]);

    fs::write(primary.join("Studies/Leaf.png"), b"changed").unwrap();
    assert_ne!(before, block(backend.directory_stamp()));
    let before = block(backend.list(1_000)).unwrap().dir_stamp;
    assert_eq!(before, block(backend.directory_stamp()));
    fs::write(primary.join("Dusk.webp"), b"RIFF\0\0\0\0WEBP").unwrap();
    assert_ne!(before, block(backend.directory_stamp()));
    let harbour = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Harbour.psd").unwrap() };
    let opened = block(backend.open_file(&harbour)).unwrap();
    assert_eq!(opened.local_path.as_deref(), Some(primary.join("Harbour.psd").as_path()));
    let _ = fs::remove_dir_all(&primary);
    let _ = fs::remove_dir_all(&cache);
}

fn home_with_private_trash(label: &str) -> (PathBuf, PathBuf, PathBuf, NativeGalleryBackend) {
    let dir = temp_dir(label);
    let (home, private) = (dir.join("Capy Canvas"), dir.join("data").join("recently-deleted"));
    let backend = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None },
            path: home.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(dir.join("cache")),
    )
    .with_trash_root(private.clone());
    (dir, home, private, backend)
}

#[test]
fn a_home_deletion_goes_to_the_private_trash_and_restores_to_its_folder() {
    let (dir, home, private, b) = home_with_private_trash("private-trash");
    let pkg = sample_package_bytes([64, 64], [10, 20, 30, 255]);
    let id = block(b.create_unique_entry(&FolderId::primary(), Some("Studies/Faces"), "Nose")).unwrap();
    write_pkg(&b, &id, None, "Linux", pkg).unwrap();

    let trashed = moves(b.move_to_trash(std::slice::from_ref(&id), 5_000)).unwrap()[0].1.clone();
    assert!(!home.join(GALLERY_TRASH_DIR).exists(), "nothing deleted is kept in the painter's folder");
    assert!(!home.join("Studies/Faces/Nose.capy").exists());
    let kept: Vec<PathBuf> = fs::read_dir(private.join("primary").join(GALLERY_TRASH_DIR)).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(kept.iter().any(|path| path.file_name().is_some_and(|name| name == "Nose.capy")), "{kept:?}");
    let listed = block(b.list(6_000)).unwrap();
    let entry = listed.entries.iter().find(|e| e.drawing.id == trashed).expect("listed in Recently deleted");
    assert_eq!((entry.drawing.deleted_ms, entry.drawing.original_stack.as_deref()), (Some(5_000), Some("Studies/Faces")));

    let restored = moves(b.restore_from_trash(std::slice::from_ref(&trashed))).unwrap()[0].1.clone();
    assert_eq!(restored, GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Studies/Faces/Nose.capy".to_owned()).unwrap() });
    assert!(home.join("Studies/Faces/Nose.capy").is_file());
    assert!(block(b.list(7_000)).unwrap().entries.iter().all(|e| e.drawing.deleted_ms.is_none()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_drawing_already_in_the_old_home_trash_still_lists_restores_and_its_folder_goes_when_empty() {
    let (dir, home, private, b) = home_with_private_trash("legacy-trash");
    fs::create_dir_all(home.join(GALLERY_TRASH_DIR)).unwrap();
    fs::write(home.join(GALLERY_TRASH_DIR).join("Old.capy"), sample_package_bytes([64, 64], [40, 50, 60, 255])).unwrap();

    let listed = block(b.list(1_000)).unwrap();
    let old = listed.entries.iter().find(|e| e.drawing.name == "Old").expect("the old trash still lists");
    assert!(old.drawing.deleted_ms.is_some());
    assert!(home.join(GALLERY_TRASH_DIR).join("Old.capy").is_file() && !private.exists(), "listing moves nothing");

    let restored = moves(b.restore_from_trash(std::slice::from_ref(&old.drawing.id))).unwrap()[0].1.clone();
    assert_eq!(restored.entry.0, "Old.capy");
    assert!(home.join("Old.capy").is_file());
    assert!(!home.join(GALLERY_TRASH_DIR).exists(), "the emptied old trash folder is removed");
    fs::remove_dir_all(dir).unwrap();
}

fn gallery_state(listing: GalleryListing) -> GalleryState {
    GalleryState {
        listed: true,
        folders: listing.folders,
        subdirectories: listing.subfolders,
        drawings: listing.entries.into_iter().map(|entry| entry.drawing).collect(),
        importables: listing.importables,
        ..Default::default()
    }
}

fn item_names(items: &[GalleryItem]) -> Vec<String> {
    let mut names: Vec<String> = items.iter().map(|item| item.name().to_owned()).collect();
    names.sort();
    names
}

#[test]
fn recently_deleted_shows_only_through_its_sidebar_entry_and_the_old_home_folder_trash_moves_out_on_the_next_delete() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let dir = temp_dir("trash-out-of-default");
    let old = sample_package_bytes([64, 64], [40, 50, 60, 255]);
    let record = TrashRecord { deleted_ms: 500, original_stack: Some("Studies/Faces".into()) };
    let meta = serde_json::to_vec(&TrashIndex { entries: BTreeMap::from([("Old.capy".to_owned(), record)]) }).unwrap();
    let seed = |trash: PathBuf, meta_path: PathBuf| {
        for (path, bytes) in [(trash.join("Old.capy"), &old), (meta_path, &meta)] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        trash
    };
    let (native_dir, native_home, _, native) = home_with_private_trash("trash-out-of-default-native");
    let native_trash = seed(native_home.join(GALLERY_TRASH_DIR), native_home.join(GALLERY_TRASH_DIR).join(GALLERY_TRASH_META_FILE));
    let bridge = Arc::new(android::tests::MockAndroidBridge::new(&dir.join("android")));
    let roots = crate::storage::StorageRoots::within(&dir.join("android/app"));
    let android = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
    let android_trash = seed(bridge.mediastore_dir.join("_.recently-deleted"), roots.state.join("gallery-trash-meta.json"));
    let memory = MemoryStore::new(false, false);
    memory.put_file(&FolderId::primary(), &join_rel(GALLERY_TRASH_DIR, "Old.capy"), old.clone(), 500);
    memory.put_file(&FolderId::primary(), &join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE), meta.clone(), 500);
    let browser = FolderGallery::with_memory_cache(memory);
    let cases: [(_, &dyn GalleryBackend, _); 3] = [
        ("native", &native, Some((native_home.as_path(), native_trash.as_path()))),
        ("android", &android, Some((bridge.mediastore_dir.as_path(), android_trash.as_path()))),
        ("browser storage", &browser, None),
    ];

    for (name, backend, home) in cases {
        for (stem, color) in [("Keep", [200, 40, 20, 255]), ("Gone", [20, 120, 220, 255])] {
            let id = block(backend.create_unique_entry(&FolderId::primary(), None, stem)).unwrap();
            write_pkg(backend, &id, None, "Test", sample_package_bytes([64, 64], color)).unwrap();
        }
        let gone = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Gone.capy".to_owned()).unwrap() };
        let trashed = moves(backend.move_to_trash(std::slice::from_ref(&gone), 5_000)).unwrap()[0].1.clone();

        let listed = gallery_state(block(backend.list(6_000)).unwrap());
        assert_eq!(item_names(&listed.visible_items()), ["Keep"], "{name}: the default folder shows only what is in it");
        assert!(listed.subdirectories.is_empty(), "{name}: {:?}", listed.subdirectories);
        let sidebar = listed.sidebar(caps, &en);
        assert_eq!(sidebar[0].count, Some(1), "{name}");
        assert!(sidebar.iter().all(|entry| entry.depth == 0), "{name}: no folder row under the default folder");
        let trash_entry = sidebar.iter().find(|entry| matches!(entry.kind, GallerySidebarKind::Trash));
        assert_eq!(trash_entry.and_then(|entry| entry.count), Some(2), "{name}");
        let trash = GalleryState { route: GalleryRoute::Trash, ..listed }.view(caps, false, &en);
        assert_eq!(item_names(&trash.items), ["Gone", "Old"], "{name}");
        assert_eq!(trash.path.iter().map(|segment| segment.label.as_str()).collect::<Vec<_>>(), ["Recently deleted"], "{name}");
        if let Some((home, earlier_trash)) = home {
            assert!(!home.join("Gone.capy").exists() && !home.join("recently-deleted").exists(), "{name}");
            assert!(!earlier_trash.exists(), "{name}: the next delete moves the old trash out of the default folder");
        }

        let old_ref = trash.items.iter().find_map(|item| match item {
            GalleryItem::Drawing(drawing) if drawing.name == "Old" => Some(drawing.id.clone()),
            _ => None,
        });
        moves(backend.restore_from_trash(&[trashed, old_ref.unwrap()])).unwrap();
        let restored = gallery_state(block(backend.list(7_000)).unwrap());
        assert_eq!(item_names(&restored.visible_items()), ["Gone", "Keep", "Studies"], "{name}");
        assert!(restored.drawings.iter().any(|d| d.name == "Old" && d.stack.as_deref() == Some("Studies/Faces")), "{name}: {:?}", restored.drawings);
        assert_eq!(restored.trash_count(), 0, "{name}");
        if let Some((home, _)) = home {
            assert!(home.join("Studies/Faces/Old.capy").is_file(), "{name}");
        }
    }
    fs::remove_dir_all(native_dir).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_folder_inside_that_gives_no_list_stops_delete_ungroup_and_rename_before_anything_moves() {
    type Change = fn(&FolderGallery<MemoryStore>) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    let changes: [(&str, Change); 5] = [
        ("delete", |gallery| {
            let listed = block(gallery.list(1_000)).unwrap();
            let drawings: Vec<_> = listed.entries.into_iter().map(|entry| entry.drawing.id).collect();
            let mut dirs = listed.subfolders;
            dirs.sort_by_key(|(_, path)| std::cmp::Reverse(path.split('/').count()));
            moves(gallery.delete_folders(&dirs, &drawings, 1_000))
        }),
        ("ungroup", |gallery| moves(gallery.ungroup_folder(&FolderId::primary(), "Studies"))),
        ("rename", |gallery| moves(gallery.rename_stack(None, "Studies", "Seaside"))),
        ("duplicate", |gallery| moves(gallery.duplicate_folder(&[(FolderId::primary(), "Studies".into())], &FolderId::primary(), "Studies 2"))),
        ("move", |gallery| moves(gallery.move_to_stack(&[], &[(FolderId::primary(), "Studies".into(), "Archive/Studies".into())], "Archive"))),
    ];
    let pkg = sample_package_bytes([32, 32], [1, 2, 3, 255]);
    for (name, change) in changes {
        let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
        for rel in ["Studies/Page.capy", "Studies/Faces/Old.capy"] { gallery.store().put_file(&FolderId::primary(), rel, pkg.clone(), 500); }
        *gallery.store().unreachable_dir.lock().unwrap() = Some("Studies/Faces");
        let listed = block(gallery.list(1_000)).unwrap();
        assert_eq!(listed.entries.iter().map(|entry| entry.drawing.name.as_str()).collect::<Vec<_>>(), ["Page"], "{name}: the Gallery shows the rest");

        let refused = change(&gallery);
        assert!(matches!(refused, Err(GalleryBackendError::Unreachable(_))), "{name}: {refused:?}");
        for rel in ["Studies/Page.capy", "Studies/Faces/Old.capy"] { assert!(gallery.store().read_bytes(&FolderId::primary(), rel).is_some(), "{name}: {rel} stays"); }

        *gallery.store().unreachable_dir.lock().unwrap() = None;
        assert!(change(&gallery).is_ok(), "{name}");
    }
}

#[test]
fn save_target_gallery_missing_and_deleted_folder_never_recreate() {
    let v1 = sample_package_bytes([128, 128], [10, 20, 30, 255]);
    let v2 = sample_package_bytes([128, 128], [200, 30, 40, 255]);

    let mem = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let id = block(mem.create_unique_entry(&FolderId::primary(), None, "Removed")).unwrap();
    let saved = write_pkg(&mem, &id, None, "Linux", v1.clone()).unwrap();
    mem.store().inject_before_commit(Box::new(|data| {
        data.get_mut(&FolderId::primary()).unwrap().files.remove("Removed.capy");
    }));
    let res = write_pkg(&mem, &id, Some(&saved.fingerprint), "Linux", v2.clone());
    assert!(matches!(res, Err(GalleryBackendError::NotFound(_))), "expected NotFound, got {res:?}");
    assert_eq!(mem.store().read_bytes(&FolderId::primary(), "Removed.capy"), None);

    let dir = temp_dir("save-target-missing");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    let fs_backend = make_backend(&primary, None, &cache);
    let stack_id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Stack/Removed.capy").unwrap() };
    let fs_saved = write_pkg(&fs_backend, &stack_id, None, "Linux", v1).unwrap();
    let stack_dir = primary.join("Stack");
    let target_path = stack_dir.join("Removed.capy");
    let delete_path = target_path.clone();
    let fs_res = block(fs_backend.write_package(
        &stack_id,
        WriteTo::Over { known: std::slice::from_ref(&fs_saved.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) },
        "Linux",
        &AtomicBool::new(false),
        Box::new(move |w| {
            fs::remove_file(&delete_path).unwrap();
            w.write_all(&v2).map_err(|e| e.to_string())
        }),
    ));
    assert!(matches!(fs_res, Err(GalleryBackendError::NotFound(_))), "expected NotFound, got {fs_res:?}");
    assert!(!target_path.exists());

    fs::remove_dir_all(&stack_dir).unwrap();
    let folder_gone = write_pkg(&fs_backend, &stack_id, Some(&fs_saved.fingerprint), "Linux", b"v3".to_vec());
    assert!(matches!(folder_gone, Err(GalleryBackendError::NotFound(_))), "expected NotFound for deleted folder, got {folder_gone:?}");
    assert!(!stack_dir.exists(), "saving a known file must not recreate its deleted folder");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_location_lost_during_a_save_is_unreachable_and_not_a_gone_file() {
    let dir = temp_dir("save-location-lost");
    let (added, unplugged) = (dir.join("added"), dir.join("unplugged"));
    fs::create_dir_all(&added).unwrap();
    let id = GalleryRef { folder: FolderId("added".into()), entry: GalleryEntryId::new("Stack/Kept.capy").unwrap() };
    let root = GalleryFolderRoot { id: id.folder.clone(), role: FolderRole::Custom, kind: GalleryFolderKind::Added { label: "Added".into(), place: None }, path: added.clone(), access_override: None };
    let backend = NativeGalleryBackend::new(vec![root], ThumbnailCache::new(dir.join("cache")));
    let saved = write_pkg(&backend, &id, None, "Linux", b"v1".to_vec()).unwrap();
    assert!(block(backend.has_folder(&id.folder, "Stack")) && !block(backend.has_folder(&id.folder, "Stack/Deeper")));
    let (from, to) = (added.clone(), unplugged.clone());
    let lost = block(backend.write_package(
        &id,
        WriteTo::Over { known: std::slice::from_ref(&saved.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) },
        "Linux",
        &AtomicBool::new(false),
        Box::new(move |w| {
            fs::rename(&from, &to).unwrap();
            w.write_all(b"v2").map_err(|e| e.to_string())
        }),
    ));
    assert!(matches!(lost, Err(GalleryBackendError::Unreachable(_))), "{lost:?}");
    assert!(!added.exists() && fs::read(unplugged.join("Stack/Kept.capy")).unwrap() == b"v1");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_save_whose_staging_finds_nothing_says_gone_only_when_the_file_is() {
    let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    let id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Kept.capy").unwrap() };
    let saved = write_pkg(&gallery, &id, None, "Linux", b"v1".to_vec()).unwrap();
    gallery.store().fail("staging", Fault::Dark);
    let save = || write_pkg(&gallery, &id, Some(&saved.fingerprint), "Linux", b"v2".to_vec());
    assert!(matches!(save(), Err(GalleryBackendError::Unreachable(_))), "{:?}", save());
    gallery.store().data.lock().unwrap().get_mut(&id.folder).unwrap().files.remove("Kept.capy");
    assert!(matches!(save(), Err(GalleryBackendError::NotFound(_))), "{:?}", save());
}

#[test]
fn save_target_gallery_tampered_and_save_checked_faults() {
    let evicted = Arc::new(AtomicBool::new(false));
    let ev = Arc::clone(&evicted);
    let mem = MemoryStore::new(false, false).with_cloud_probe(Arc::new(move |_, _| {
        if ev.load(Ordering::Acquire) { CloudState::Evicted } else { CloudState::Local }
    }));
    let folder = FolderId::primary();
    let write_bytes = |data: Vec<u8>| move |w: &mut dyn Write| w.write_all(&data).map_err(|e| e.to_string());

    let (_, s1, _) = block(save_checked(&mem, &folder, "Check.capy", WriteTo::New, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v1".to_vec()))).unwrap();
    let (_, _, name_taken) = block(save_checked(&mem, &folder, "Check.capy", WriteTo::New, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v1-new".to_vec()))).unwrap();
    assert_eq!(name_taken.as_deref(), Some("Check (Linux)"));

    let (_, _, unknown_present) = block(save_checked(&mem, &folder, "Check.capy", WriteTo::Over { known: &[], guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v2".to_vec()))).unwrap();
    assert_eq!(unknown_present.as_deref(), Some("Check (Linux) 2"));
    assert_eq!(mem.read_bytes(&folder, "Check.capy").as_deref(), Some(&b"v1"[..]));

    let unknown_missing = block(save_checked(&mem, &folder, "Absent.capy", WriteTo::Over { known: &[], guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), &mut write_bytes(b"x".to_vec())));
    assert!(matches!(unknown_missing, Err(GalleryBackendError::NotFound(_))));

    mem.tamper_next_write(b"different bytes on disk".to_vec());
    let tampered = block(save_checked(&mem, &folder, "Check.capy", WriteTo::Over { known: std::slice::from_ref(&s1.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v3".to_vec())));
    assert!(matches!(tampered, Err(GalleryBackendError::Unverified { .. })), "tampered write must fail read-back, got {tampered:?}");

    evicted.store(true, Ordering::Release);
    let unreadable = block(save_checked(&mem, &folder, "Check.capy", WriteTo::Over { known: std::slice::from_ref(&s1.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v4".to_vec())));
    assert!(matches!(unreadable, Err(GalleryBackendError::Unreachable(_))));
}

#[test]
fn save_target_flatpak_single_file_dir_refuses_beside_without_publishing() {
    assert!(native::is_flatpak_single_file_dir(Path::new("/run/user/1000/doc/a1b2c3d4")));
    assert!(native::is_flatpak_single_file_dir(Path::new("/run/user/1000/doc/a1b2c3d4/")));
    assert!(!native::is_flatpak_single_file_dir(Path::new("/run/user/1000/doc/a1b2c3d4/folder")));
    assert!(!native::is_flatpak_single_file_dir(Path::new("/run/user/abc/doc/a1b2c3d4")));
    assert!(!native::is_flatpak_single_file_dir(Path::new("/home/artist/Drawings")));

    let portal_fs = FsStore::for_local_dir(PathBuf::from("/run/user/1000/doc/a1b2c3d4"), None, None);
    let portal_stems = block(portal_fs.existing_stems(&FolderId::primary(), ""));
    assert!(matches!(portal_stems, Err(GalleryBackendError::CannotCreateBeside(_))));

    struct PortalStore(MemoryStore);
    impl SaveStore for PortalStore {
        fn existing_stems<'a>(&'a self, _: &'a FolderId, _: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
            ready(Err(GalleryBackendError::CannotCreateBeside("single file".into())))
        }
        fn commit_staged<'a>(&'a self, f: &'a FolderId, p: &'a str, over: Over<'a>, s: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            self.0.commit_staged(f, p, over, s)
        }
        fn observe_file<'a>(&'a self, f: &'a FolderId, p: &'a str, l: Option<u64>) -> GalleryFuture<'a, FileObservation> {
            self.0.observe_file(f, p, l)
        }
    }

    let store = PortalStore(MemoryStore::new(false, false));
    let folder = FolderId::primary();
    store.0.put_file(&folder, "Art.capy", b"rival".to_vec(), 1_000);
    let old_fp = DestinationFingerprint::read(&b"mine"[..]).unwrap();
    let staged = StagedStoreWrite::Bytes(b"updated".to_vec(), DestinationFingerprint::read(&b"updated"[..]).unwrap());
    let res = block(save_staged(&store, &folder, "Art.capy", WriteTo::Over { known: std::slice::from_ref(&old_fp), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), Ok(staged)));
    assert!(matches!(res, Err(GalleryBackendError::CannotCreateBeside(_))), "expected CannotCreateBeside, got {res:?}");
    assert_eq!(store.0.read_bytes(&folder, "Art.capy").as_deref(), Some(&b"rival"[..]));
    assert_eq!(block(store.0.list(&folder, "")).unwrap().so_far().len(), 1);
}

fn save_with_a_change_after_the_look(store: &MemoryStore, change: BeforeCommitHook) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
    let folder = FolderId::primary();
    let print = |bytes: &[u8]| DestinationFingerprint::read(bytes).unwrap();
    store.put_file(&folder, "Sketch.capy", b"original".to_vec(), 1_000);
    store.inject_before_commit(change);
    let staged = StagedStoreWrite::Bytes(b"ours".to_vec(), print(b"ours"));
    let known = [print(b"original")];
    block(save_staged(store, &folder, "Sketch.capy", WriteTo::Over { known: &known, guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &AtomicBool::new(false), Ok(staged)))
}

#[test]
fn save_target_changed_between_the_look_and_the_write_stays_and_ours_goes_beside() {
    let (store, folder) = (MemoryStore::new(false, false), FolderId::primary());
    let (path, _, copy) = save_with_a_change_after_the_look(&store, Box::new(|data| {
        MemoryStore::put_file_in(data, &FolderId::primary(), "Sketch.capy", b"theirs".to_vec(), 2_500);
    })).unwrap();
    assert_eq!((path.as_str(), copy.as_deref()), ("Sketch (Linux).capy", Some("Sketch (Linux)")));
    assert_eq!(store.read_bytes(&folder, "Sketch.capy").as_deref(), Some(&b"theirs"[..]));
    assert_eq!(store.read_bytes(&folder, &path).as_deref(), Some(&b"ours"[..]));
}

#[test]
fn save_target_deleted_between_the_look_and_the_write_is_not_created_again() {
    let store = MemoryStore::new(false, false);
    let saved = save_with_a_change_after_the_look(&store, Box::new(|data| {
        data.get_mut(&FolderId::primary()).unwrap().files.clear();
    }));
    assert!(matches!(saved, Err(GalleryBackendError::NotFound(_))), "expected NotFound, got {saved:?}");
    assert!(store.is_empty_folder(&FolderId::primary()));
}

#[test]
fn save_target_gallery_icloud_placeholder_not_recreated_and_reserves_name() {
    let dir = temp_dir("save-target-icloud");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    fs::create_dir_all(&primary).unwrap();
    let stub = primary.join(".Sketch.capy.icloud");
    fs::write(&stub, b"icloud-stub").unwrap();
    let backend = make_backend(&primary, None, &cache);

    let free = block(backend.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
    assert_eq!(free.entry.0, "Sketch 2.capy");

    let bound = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Sketch.capy").unwrap() };
    assert_eq!(LocalFiles::default().observe(&primary.join("Sketch.capy"), None), FileObservation::Unreadable);
    let v1 = sample_package_bytes([64, 64], [10, 20, 30, 255]);
    let fake_fp = DestinationFingerprint::read(v1.as_slice()).unwrap();
    let res = write_pkg(&backend, &bound, Some(&fake_fp), "Mac", v1);
    assert!(res.is_err(), "placeholder must refuse write, got {res:?}");
    assert!(!primary.join("Sketch.capy").exists());
    assert_eq!(fs::read(&stub).unwrap(), b"icloud-stub");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_target_gallery_evicted_cloud_file_refuses_write_and_starts_download() {
    let dir = temp_dir("save-target-evicted");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    fs::create_dir_all(&primary).unwrap();
    let placeholder = primary.join("Cloud.capy");
    fs::write(&placeholder, b"onedrive-placeholder").unwrap();
    let downloads = Arc::new(AtomicUsize::new(0));
    let dl = Arc::clone(&downloads);
    let backend = make_backend(&primary, None, &cache)
        .with_cloud_probe(Arc::new(|_, _| CloudState::Evicted))
        .with_download_starter(Arc::new(move |_| {
            dl.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));

    let bound = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Cloud.capy").unwrap() };
    let v1 = sample_package_bytes([64, 64], [50, 60, 70, 255]);
    let fp = DestinationFingerprint::read(b"onedrive-placeholder".as_slice()).unwrap();
    let res = write_pkg(&backend, &bound, Some(&fp), "Windows", v1);
    assert!(res.is_err(), "evicted file must refuse write, got {res:?}");
    assert_eq!(fs::read(&placeholder).unwrap(), b"onedrive-placeholder");
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_target_gallery_conflict_encodes_once_and_save_twice_updates_same_file() {
    let dir = temp_dir("save-target-once");
    let (primary, cache) = (dir.join("primary"), dir.join("cache"));
    let backend = make_backend(&primary, None, &cache);
    let v1 = sample_package_bytes([64, 64], [1, 2, 3, 255]);
    let v2 = sample_package_bytes([64, 64], [4, 5, 6, 255]);
    let v3 = sample_package_bytes([64, 64], [7, 8, 9, 255]);
    let rival = sample_package_bytes([64, 64], [99, 88, 77, 255]);

    let id = block(backend.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
    let s1 = write_pkg(&backend, &id, None, "Linux", v1).unwrap();
    let s2 = write_pkg(&backend, &id, Some(&s1.fingerprint), "Linux", v2.clone()).unwrap();
    assert_eq!((&s2.id, s2.conflict_copy.as_deref()), (&id, None));
    assert_eq!(fs::read(primary.join("Sketch.capy")).unwrap(), v2);

    let encodes = Arc::new(AtomicUsize::new(0));
    let encodes_c = Arc::clone(&encodes);
    let target_path = primary.join("Sketch.capy");
    let rival_c = rival.clone();
    let v3_c = v3.clone();
    let conflict = block(backend.write_package(
        &id,
        WriteTo::Over { known: std::slice::from_ref(&s2.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) },
        "Linux",
        &AtomicBool::new(false),
        Box::new(move |w| {
            encodes_c.fetch_add(1, Ordering::SeqCst);
            fs::write(&target_path, &rival_c).unwrap();
            w.write_all(&v3_c).map_err(|e| e.to_string())
        }),
    )).unwrap();
    assert_eq!(conflict.conflict_copy.as_deref(), Some("Sketch (Linux)"));
    assert_eq!(encodes.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read(primary.join("Sketch.capy")).unwrap(), rival);
    assert_eq!(fs::read(primary.join("Sketch (Linux).capy")).unwrap(), v3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_checked_unverified_sibling_reports_sibling_target_not_original() {
    let mem = MemoryStore::new(false, false);
    let folder = FolderId::primary();
    let write_bytes = |data: Vec<u8>| move |w: &mut dyn Write| w.write_all(&data).map_err(|e| e.to_string());
    let (_, s1, _) = block(save_checked(&mem, &folder, "Orig.capy", WriteTo::New, "Linux", &AtomicBool::new(false), &mut write_bytes(b"v1".to_vec()))).unwrap();
    mem.put_file(&folder, "Orig.capy", b"changed externally".to_vec(), 2_000);
    mem.tamper_next_write(b"corrupt sibling".to_vec());
    let err = block(save_checked(
        &mem,
        &folder,
        "Orig.capy",
        WriteTo::Over { known: std::slice::from_ref(&s1.fingerprint), guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) },
        "Linux",
        &AtomicBool::new(false),
        &mut write_bytes(b"v2".to_vec()),
    ))
    .unwrap_err();
    match err {
        GalleryBackendError::Unverified { target, written, .. } => {
            assert_eq!(target, "Orig (Linux).capy");
            assert_eq!(written, vec![DestinationFingerprint::read(&b"v2"[..]).unwrap()]);
        }
        other => panic!("expected Unverified for sibling, got {other:?}"),
    }
}

fn at(folder: FolderId, rel: &str) -> GalleryRef { GalleryRef { folder, entry: GalleryEntryId::new(rel).unwrap() } }

fn answers(change: &GalleryChange) -> Vec<String> {
    change.files.iter().map(|(from, done)| {
        let done = match done {
            FileChange::Moved(to) => format!("moved to {}/{}", to.folder.0, to.entry.0),
            FileChange::Removed => "removed".into(),
            FileChange::Doubled { to, old_seen, .. } => format!("also at {}/{}, old one {}", to.folder.0, to.entry.0, if *old_seen { "seen" } else { "not seen" }),
            FileChange::Failed(_) => "failed".into(),
        };
        format!("{}: {done}", from.entry.file_name())
    }).collect()
}

#[test]
fn every_drawing_of_a_batch_gets_its_own_answer_and_a_failure_stops_none_of_the_others() {
    type Change = fn(&FolderGallery<MemoryStore>, &[GalleryRef]) -> GalleryChange;
    let (home, device, trash) = (FolderId::primary(), FolderId::fallback(), GALLERY_TRASH_DIR);
    let cases: [(&str, String, Change, [String; 2]); 8] = [
        ("stack", String::new(), |g, ids| block(g.move_to_stack(ids, &[], "Sea")), [format!("moved to {}/Sea/", home.0), "failed".into()]),
        ("unstack", "Sea/".into(), |g, ids| block(g.unstack(ids)), [format!("moved to {}/", home.0), "failed".into()]),
        ("ungroup", "Sea/".into(), |g, _| block(g.ungroup_folder(&FolderId::primary(), "Sea")), [format!("moved to {}/", home.0), "failed".into()]),
        ("trash", String::new(), |g, ids| block(g.move_to_trash(ids, 5_000)), [format!("moved to {}/{trash}/", home.0), "failed".into()]),
        ("restore", format!("{trash}/"), |g, ids| block(g.restore_from_trash(ids)), [format!("moved to {}/", home.0), "failed".into()]),
        ("delete", format!("{trash}/"), |g, ids| block(g.delete_permanently(ids)), ["removed".into(), "failed".into()]),
        ("empty", format!("{trash}/"), |g, _| block(g.empty_trash()), ["removed".into(), "failed".into()]),
        ("place", String::new(), |g, ids| block(g.move_to_location(ids, &FolderId::fallback(), None)), [format!("moved to {}/", device.0), format!("also at {}/B.capy, old one seen", device.0)]),
    ];
    for (name, dir, change, [done, refused]) in cases {
        let gallery = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
        let ids: Vec<_> = ["A", "B", "C"].map(|stem| at(home.clone(), &format!("{dir}{stem}.capy"))).into();
        for id in &ids { gallery.store().put_file(&home, &id.entry.0, id.entry.0.clone().into_bytes(), 500); }
        gallery.store().fail(&ids[1].entry.0, Fault::Stays);

        let change = change(&gallery, &ids);
        let file = |stem: &str| if done == "removed" { format!("{stem}.capy: removed") } else { format!("{stem}.capy: {done}{stem}.capy") };
        assert_eq!(answers(&change), [file("A"), format!("B.capy: {refused}"), file("C")], "{name}");
        assert_eq!(change.first_error(), Some(&GalleryBackendError::Io("The file is in use".into())), "{name}");
        assert_eq!(gallery.store().read_bytes(&home, &ids[1].entry.0), Some(ids[1].entry.0.clone().into_bytes()), "{name}: the refused one stays");
        for id in [&ids[0], &ids[2]] { assert!(gallery.store().read_bytes(&home, &id.entry.0).is_none(), "{name}: {id:?} went"); }
        for (_, to) in change.moved() { assert!(gallery.store().read_bytes(&to.folder, &to.entry.0).is_some(), "{name}: {to:?} arrived"); }
    }
}

#[test]
fn after_a_failed_move_the_answer_is_what_both_places_hold() {
    let (home, device) = (FolderId::primary(), FolderId::fallback());
    for (fault, answer) in [
        (Fault::Stays, "also at device/Sea/A.capy, old one seen"),
        (Fault::GoneAnyway, "moved to device/Sea/A.capy"),
        (Fault::GoesDark, "also at device/Sea/A.capy, old one not seen"),
        (Fault::Dark, "failed"),
    ] {
        let gallery = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
        gallery.store().put_file(&home, "A.capy", b"drawing".to_vec(), 500);
        gallery.store().fail("A.capy", fault);
        let change = block(gallery.move_to_location(&[at(home.clone(), "A.capy")], &device, Some("Sea")));
        assert_eq!(answers(&change), [format!("A.capy: {}", answer.replace("device/", &format!("{}/", device.0)))]);
        assert_eq!(gallery.store().read_bytes(&device, "Sea/A.capy").is_some(), fault != Fault::Dark);
    }
    let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, true));
    gallery.store().put_file(&home, "cat.capy", b"drawing".to_vec(), 500);
    gallery.store().fail("cat.capy", Fault::Stays);
    assert_eq!(answers(&block(gallery.rename_drawing(&at(home.clone(), "cat.capy"), "Cat"))), ["cat.capy: failed"], "one file under both spellings is not two");
}

#[test]
fn a_folder_rename_that_stops_halfway_tells_where_each_drawing_is() {
    let home = FolderId::primary();
    let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    for stem in ["A", "B", "C"] { gallery.store().put_file(&home, &format!("Sea/{stem}.capy"), b"drawing".to_vec(), 500); }
    gallery.store().fail("Sea/B.capy", Fault::Stays);
    let change = block(gallery.rename_stack(None, "Sea", "Ocean"));
    assert_eq!(answers(&change), [format!("A.capy: moved to {}/Ocean/A.capy", home.0), "B.capy: failed".into(), "C.capy: failed".into()]);
    assert_eq!(change.error, Some(GalleryBackendError::Io("The file is in use".into())), "the folder kept its old name");

    let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, false));
    gallery.store().put_file(&home, "Sea/A.capy", b"drawing".to_vec(), 500);
    gallery.store().inject_before_commit(Box::new(|data| MemoryStore::put_file_in(data, &FolderId::primary(), "Ocean/A.capy", b"someone else's".to_vec(), 600)));
    assert_eq!(answers(&block(gallery.rename_stack(None, "Sea", "Ocean"))), ["A.capy: failed"], "a folder that was there already holds other drawings");
}

#[test]
fn the_trash_keeps_the_date_and_place_of_every_drawing_that_is_in_it() {
    let (home, private) = (FolderId::primary(), FolderId("private-trash".into()));
    let gallery = FolderGallery::with_memory_cache(MemoryStore::new(false, false).with_trash(private.clone()));
    let store = gallery.store();
    for stem in ["A", "B"] { store.put_file(&home, &format!("Sea/{stem}.capy"), b"drawing".to_vec(), 500); }
    let index = || {
        let meta = store.read_bytes(&private, &join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE)).map(|raw| TrashIndex::parse_lenient(&raw).unwrap()).unwrap_or_default();
        meta.entries.into_iter().map(|(name, record)| (name, record.deleted_ms, record.original_stack)).collect::<Vec<_>>()
    };
    let record = |name: &str| (name.to_owned(), 5_000, Some("Sea".to_owned()));

    store.fail("Sea/A.capy", Fault::Stays);
    store.fail("Sea/B.capy", Fault::Dark);
    let change = block(gallery.move_to_trash(&[at(home.clone(), "Sea/A.capy"), at(home.clone(), "Sea/B.capy")], 5_000));
    assert_eq!(answers(&change), [format!("A.capy: also at {}/{GALLERY_TRASH_DIR}/A.capy, old one seen", private.0), "B.capy: failed".into()]);
    assert_eq!(index(), [record("A.capy")], "only the copy that is in the trash has an entry");

    store.faults.lock().unwrap().clear();
    let in_trash = |stem: &str| at(private.clone(), &format!("{GALLERY_TRASH_DIR}/{stem}.capy"));
    assert_eq!(moves(gallery.move_to_trash(&[at(home.clone(), "Sea/B.capy")], 5_000)).unwrap().len(), 1);
    store.fail(&in_trash("A").entry.0, Fault::Stays);
    let change = block(gallery.restore_from_trash(&[in_trash("A"), in_trash("B")]));
    assert_eq!(answers(&change), [format!("A.capy: also at {}/Sea/A 2.capy, old one seen", home.0), format!("B.capy: moved to {}/Sea/B.capy", home.0)]);
    assert_eq!(index(), [record("A.capy")]);

    assert_eq!(answers(&block(gallery.empty_trash())), ["A.capy: failed"]);
    assert_eq!(index(), [record("A.capy")], "a trash that could not be emptied keeps its dates");
    store.faults.lock().unwrap().clear();
    assert_eq!(answers(&block(gallery.empty_trash())), ["A.capy: removed"]);
    assert_eq!(index(), []);
}

struct Paced { store: FsStore, writing: AtomicUsize }

impl SaveStore for Paced {
    fn existing_stems<'a>(&'a self, folder: &'a FolderId, dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> { self.store.existing_stems(folder, dir) }
    fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        Box::pin(async move {
            std::future::poll_fn(|context| {
                context.waker().wake_by_ref();
                if self.writing.fetch_add(1, Ordering::AcqRel) < 3 { Poll::Pending } else { Poll::Ready(()) }
            }).await;
            self.store.commit_staged(folder, rel, over, staged).await
        })
    }
    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> { self.store.observe_file(folder, rel, limit) }
}

impl Paced {
    fn at(dir: &Path) -> Self { Self { store: FsStore::for_local_dir(dir.to_path_buf(), None, None), writing: AtomicUsize::new(0) } }

    async fn save(&self, rel: &str, known: &[u8], bytes: &[u8], cancelled: &AtomicBool) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
        let folder = FolderId::primary();
        let staged = self.store.stage_write(&folder, split_rel(rel).0, false, &mut |out: &mut dyn Write| out.write_all(bytes).map_err(|error| error.to_string())).await;
        let known = [DestinationFingerprint::read(known).unwrap()];
        let guard = ReadyGuard::new(Ok(WritePermit::for_file(DestinationFingerprint::read(bytes).unwrap())));
        save_staged(self, &folder, rel, WriteTo::Over { known: &known, guard: &guard }, "Linux", cancelled, staged).await
    }
}

fn drawings_dir(label: &str) -> PathBuf {
    let dir = temp_dir(label);
    fs::create_dir(dir.join("Sea")).unwrap();
    fs::write(dir.join("Sea/Art.capy"), b"original").unwrap();
    dir
}

type Saving<'a, T> = std::pin::Pin<Box<dyn Future<Output = Result<T, GalleryBackendError>> + 'a>>;

fn begun<'a, T>(mut write: Saving<'a, T>, writing: &AtomicUsize) -> Saving<'a, T> {
    block(std::future::poll_fn(|context| {
        if writing.load(Ordering::Acquire) == 0 { assert!(write.as_mut().poll(context).is_pending()); }
        if writing.load(Ordering::Acquire) == 0 { Poll::Pending } else { Poll::Ready(()) }
    }));
    write
}

fn stuck_write(never: &AtomicBool) -> Saving<'_, ()> {
    let writing = Arc::new(AtomicUsize::new(0));
    let begins = Arc::clone(&writing);
    begun(Box::pin(async move {
        let staged = StagedStoreWrite::stage_bytes(None, b"stuck").map_err(GalleryBackendError::Io)?;
        let _r = begin_replacing(Ok(&staged), &ReadyGuard::new(Ok(WritePermit::without_storage())), never).await?;
        begins.store(1, Ordering::Release);
        std::future::pending::<()>().await;
        Ok(())
    }), &writing)
}

struct Woken(AtomicBool);
impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) { self.0.store(true, Ordering::Release); }
}

#[test]
fn two_saves_to_one_file_take_turns_and_the_second_sees_the_first() {
    for gallery_first in [true, false] {
        let (dir, never) = (drawings_dir("two-saves"), AtomicBool::new(false));
        let (gallery, outside) = (Paced::at(&dir), Paced::at(&dir.join("Sea")));
        let mut saves = [(&gallery, "Sea/Art.capy", b"from the gallery".as_slice()), (&outside, "Art.capy", b"from outside")];
        if !gallery_first { saves.reverse(); }
        let [(_, _, kept), (_, _, beside)] = saves;
        let [first, second] = saves.map(|(store, rel, bytes)| Box::pin(store.save(rel, b"original", bytes, &never)));
        let (first, second) = block(join(begun(first, &saves[0].0.writing), second));
        assert_eq!((first.unwrap().2, second.unwrap().2.as_deref()), (None, Some("Art (Linux)")));
        assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), kept);
        assert_eq!(fs::read(dir.join("Sea/Art (Linux).capy")).unwrap(), beside);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_cancelled_wait_writes_nothing_and_lets_the_next_save_go() {
    let (dir, never, cancelled) = (drawings_dir("cancelled-wait"), AtomicBool::new(false), AtomicBool::new(false));
    let (one, two) = (Paced::at(&dir), Paced::at(&dir));
    let stuck = stuck_write(&never);
    let mut waiting = std::pin::pin!(one.save("Sea/Art.capy", b"original", b"cancelled", &cancelled));
    let mut next = Box::pin(two.save("Sea/Art.capy", b"original", b"next", &never));
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    let waker = std::task::Waker::from(Arc::clone(&woken));
    let mut context = std::task::Context::from_waker(&waker);
    assert!(waiting.as_mut().poll(&mut context).is_pending() && block(poll_immediate(&mut next)).is_none());
    assert!(!woken.0.load(Ordering::Acquire));
    layer_core::cancel(&cancelled);
    assert!(woken.0.load(Ordering::Acquire), "cancelling wakes the waiting save");
    assert!(matches!(waiting.as_mut().poll(&mut context), Poll::Ready(Err(GalleryBackendError::Io(_)))));
    assert!(block(poll_immediate(&mut next)).is_none(), "a running write keeps its turn");
    assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), b"original");
    drop(stuck);
    assert_eq!(block(next).unwrap().2, None);
    assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), b"next");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_cancel_during_the_last_look_writes_nothing_but_a_missing_file_is_told_first() {
    for there in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&cancelled);
        let store = MemoryStore::new(false, false).with_cloud_probe(Arc::new(move |_, _| { layer_core::cancel(&cancel); CloudState::Local }));
        let folder = FolderId::primary();
        if there { store.put_file(&folder, "Art.capy", b"original".to_vec(), 1_000); }
        let known = [DestinationFingerprint::read(&b"original"[..]).unwrap()];
        let staged = StagedStoreWrite::stage_bytes(None, b"newer").map_err(GalleryBackendError::Io);
        let saved = block(save_staged(&store, &folder, "Art.capy", WriteTo::Over { known: &known, guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "Linux", &cancelled, staged));
        assert!(if there { matches!(saved, Err(GalleryBackendError::Io(_))) } else { matches!(saved, Err(GalleryBackendError::NotFound(_))) }, "{saved:?}");
        assert_eq!(store.read_bytes(&folder, "Art.capy"), there.then(|| b"original".to_vec()));
    }
}

#[test]
fn a_stuck_write_does_not_hold_up_a_new_file() {
    let (dir, never) = (drawings_dir("stuck-write"), AtomicBool::new(false));
    let gallery = FolderGallery::with_memory_cache(FsStore::for_local_dir(dir.clone(), None, None));
    let _stuck = stuck_write(&never);
    let id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("New.capy").unwrap() };
    let saved = block(poll_immediate(gallery.write_package(&id, WriteTo::New, "Linux", &never, Box::new(|out| out.write_all(b"new").map_err(|error| error.to_string())))));
    assert!(matches!(saved, Some(Ok(_))), "{saved:?}");
    assert_eq!(fs::read(dir.join("New.capy")).unwrap(), b"new");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_move_or_delete_waits_for_the_write_so_that_no_file_comes_back_at_the_old_place() {
    type Change = fn(&FolderGallery<FsStore>, GalleryRef) -> GalleryFuture<'_, GalleryChange>;
    let changes: [(&str, Change); 3] = [
        ("Sea/Boat.capy", |gallery, id| Box::pin(async move { gallery.rename_drawing(&id, "Boat").await })),
        ("Lake/Art.capy", |gallery, _| Box::pin(gallery.rename_stack(None, "Sea", "Lake"))),
        ("", |gallery, id| Box::pin(async move { gallery.delete_permanently(&[id]).await })),
    ];
    let results = changes.map(|(new_place, change)| {
        let (dir, never) = (drawings_dir("save-and-move"), AtomicBool::new(false));
        let gallery = FolderGallery::with_memory_cache(FsStore::for_local_dir(dir.clone(), None, None));
        let store = Paced::at(&dir);
        let id = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Sea/Art.capy").unwrap() };
        let saving = begun(Box::pin(store.save("Sea/Art.capy", b"original", b"saved", &never)), &store.writing);
        let (saved, changed) = block(join(saving, change(&gallery, id)));
        let result = (saved.is_ok() && changed.first_error().is_none(), dir.join("Sea/Art.capy").exists(), fs::read(dir.join(new_place)).ok());
        fs::remove_dir_all(dir).unwrap();
        result
    });
    let moved = (true, false, Some(b"saved".to_vec()));
    assert_eq!(results, [moved.clone(), moved, (true, false, None)]);
}

#[test]
fn the_own_file_holds_the_verified_bytes_the_written_ones_or_others() {
    let print = |bytes: &[u8]| DestinationFingerprint::read(bytes).unwrap();
    let dir = temp_dir("own-file");
    let (path, id) = (dir.join("Art.capy"), GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Art.capy").unwrap() });
    let gallery = FolderGallery::with_memory_cache(FsStore::for_local_dir(dir.clone(), None, None));
    let look = |verified: Option<&DestinationFingerprint>, ours: Option<&DestinationFingerprint>| {
        let by_path = block(look_at_own_file(verified, ours, |limit| std::future::ready(LocalFiles::default().observe(&path, limit))));
        assert_eq!(by_path, block(look_at_own_file(verified, ours, |limit| gallery.observe_file(&id, limit))));
        by_path
    };
    let (verified, attempted, ours) = (print(b"verified"), print(b"an earlier attempt"), print(b"this picture"));
    for (held, answer) in [
        (b"verified".as_slice(), OwnFile::Before),
        (b"this picture", OwnFile::Ours),
        (b"an earlier attempt", OwnFile::Other),
        (b"verified and more", OwnFile::Other),
        (b"this picture and more", OwnFile::Other),
        (b"this pic", OwnFile::Other),
        (b"", OwnFile::Other),
    ] {
        fs::write(&path, held).unwrap();
        assert_eq!(look(Some(&verified), Some(&ours)), answer, "{}", String::from_utf8_lossy(held));
    }
    fs::write(&path, b"an earlier attempt").unwrap();
    assert_eq!(look(None, None), OwnFile::Other);
    assert_eq!(look(Some(&attempted), None), OwnFile::Before);
    fs::remove_file(&path).unwrap();
    assert_eq!(look(Some(&verified), Some(&ours)), OwnFile::Other);
    fs::create_dir(&path).unwrap();
    assert_eq!(look(Some(&verified), Some(&ours)), OwnFile::Other);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_permit_for_other_bytes_is_refused() {
    let (dir, never) = (drawings_dir("permit-mismatch"), AtomicBool::new(false));
    let _stuck = stuck_write(&never);
    let store = FsStore::for_local_dir(dir.clone(), None, None);
    let folder = FolderId::primary();
    let known = [DestinationFingerprint::read(&b"original"[..]).unwrap()];
    let wrong_permit = WritePermit::for_file(DestinationFingerprint::read(&b"other bytes"[..]).unwrap());
    let guard = ReadyGuard::new(Ok(wrong_permit));
    let staged = StagedStoreWrite::stage_bytes(None, b"staged bytes").map_err(GalleryBackendError::Io);
    let res = block(poll_immediate(save_staged(&store, &folder, "Sea/Art.capy", WriteTo::Over { known: &known, guard: &guard }, "Linux", &never, staged)));
    assert!(matches!(res, Some(Err(GalleryBackendError::Io(_)))), "mismatched permit must refuse before taking the turn, got {res:?}");
    assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), b"original");

    drop(_stuck);
    let stage = |bytes: &'static [u8]| block(store.stage_write(&folder, "Sea", false, &mut |w| w.write_all(bytes).map_err(|e| e.to_string())));
    let matching = WritePermit::for_file(DestinationFingerprint::read(&b"first"[..]).unwrap());
    let once = ReadyGuard::new(Ok(matching));
    let (_, meta, _) = block(save_staged(&store, &folder, "Sea/Art.capy", WriteTo::Over { known: &known, guard: &once }, "Linux", &never, stage(b"first"))).unwrap();
    assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), b"first");
    let reused = block(save_staged(&store, &folder, "Sea/Art.capy", WriteTo::Over { known: &[meta.fingerprint], guard: &once }, "Linux", &never, stage(b"second")));
    assert!(matches!(reused, Err(GalleryBackendError::Io(_))), "a used permit must not authorize a second replace, got {reused:?}");
    assert_eq!(fs::read(dir.join("Sea/Art.capy")).unwrap(), b"first");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn duplicate_folder_and_move_to_stack_handle_subfolders_limits_and_multi_root() {
    let b = FolderGallery::with_memory_cache(MemoryStore::new(true, false));
    let (primary, fallback) = (FolderId::primary(), FolderId::fallback());
    let pkg = sample_package_bytes([64, 64], [10, 80, 160, 255]);
    b.store().put_file(&primary, "Studies/Sub/Deep.capy", pkg.clone(), 1_000);
    b.store().put_dir(&primary, "Studies/Empty");
    b.store().put_file(&primary, "Studies/notes.txt", b"keep".to_vec(), 1_000);
    b.store().put_file(&fallback, "Studies/Local.capy", pkg.clone(), 1_000);
    b.store().put_file(&primary, "Loose.capy", pkg.clone(), 1_000);

    let sources = vec![(primary.clone(), "Studies".into()), (fallback.clone(), "Studies".into())];
    let doubled = block(b.duplicate_folder(&sources, &primary, "Studies 2"));
    assert_eq!((doubled.error, doubled.copies.iter().map(|id| id.entry.0.as_str()).collect::<Vec<_>>()), (None, vec!["Studies 2/Sub/Deep.capy", "Studies 2/Local.capy"]));
    assert!(b.store().has_dir(&primary, "Studies 2/Empty") && b.store().read_bytes(&primary, "Studies 2/notes.txt").is_none() && b.store().read_bytes(&primary, "Studies 2/Local.capy").is_some());
    let orig = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Studies/Sub/Deep.capy").unwrap() };
    let copy = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Studies 2/Sub/Deep.capy").unwrap() };
    assert_ne!(block(b.read_summary(&orig)).unwrap().document_id, block(b.read_summary(&copy)).unwrap().document_id);
    assert!(matches!(block(b.duplicate_folder(&sources, &primary, "Studies 2")).error, Some(GalleryBackendError::AlreadyExists(_))));
    let loose = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Loose.capy").unwrap() };
    let into_self = block(b.move_to_stack(std::slice::from_ref(&loose), &[(primary.clone(), "Studies".into(), "Studies/Sub/Studies".into())], "Studies/Sub"));
    assert!(into_self.moved().is_empty() && into_self.folders.is_empty() && matches!(into_self.error, Some(GalleryBackendError::Invalid(_))) && b.store().read_bytes(&primary, "Loose.capy").is_some());
    b.store().put_dir(&primary, "Deep/2/3/4/5/6/7/8/9");
    let too_deep = block(b.move_to_stack(std::slice::from_ref(&loose), &[(primary.clone(), "Deep".into(), "Archive/Deep".into())], "Archive"));
    assert!(too_deep.moved().is_empty() && too_deep.folders.is_empty() && matches!(too_deep.error, Some(GalleryBackendError::Invalid(_))) && b.store().read_bytes(&primary, "Loose.capy").is_some());
    let moved = block(b.move_to_stack(std::slice::from_ref(&loose), &[(primary.clone(), "Studies".into(), "Archive/Studies".into())], "Archive"));
    assert_eq!((moved.error, moved.folders, moved.files.len()), (None, vec![("Studies".into(), "Archive/Studies".into())], 2));
    assert!(b.store().has_dir(&primary, "Archive/Studies/Empty") && b.store().read_bytes(&primary, "Archive/Studies/notes.txt") == Some(b"keep".to_vec()) && b.store().read_bytes(&primary, "Archive/Loose.capy").is_some());
    b.store().put_file(&primary, "Cloud/.Ghost.capy.icloud", b"stub".to_vec(), 1_000);
    assert!(matches!(block(b.duplicate_folder(&[(primary.clone(), "Cloud".into())], &primary, "Cloud 2")).error, Some(GalleryBackendError::Unreachable(_))) && !b.store().has_dir(&primary, "Cloud 2"));
    assert!(matches!(block(b.duplicate_folder(&[(primary.clone(), "Nope".into())], &primary, "Nope 2")).error, Some(GalleryBackendError::NotFound(_))));
    assert!(matches!(block(b.move_to_stack(&[], &[(primary.clone(), "Nope".into(), "Archive/Nope".into())], "Archive")).error, Some(GalleryBackendError::NotFound(_))));
    assert!(block(b.move_to_stack(&[], &[(primary.clone(), "MissingInPrimary".into(), "Archive/MissingInPrimary".into()), (fallback.clone(), "Studies".into(), "Archive/Studies".into())], "Archive")).error.is_some());
    b.store().put_file(&fallback, "OnlyFb/One.capy", pkg, 1_000);
    let skipped = block(b.move_to_stack(&[], &[(fallback, "OnlyFb".into(), "Archive/OnlyFb".into()), (primary, "OnlyFb".into(), "Archive/OnlyFb".into())], "Archive"));
    assert_eq!((skipped.error, skipped.folders), (None, vec![("OnlyFb".into(), "Archive/OnlyFb".into())]));
}
