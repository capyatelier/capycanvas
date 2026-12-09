use super::*;
use layer_core::package::codec::{CapturedPreview, PreparedPackage};
use layer_core::package::preview::Preview;
use layer_core::{Document, DocumentNames, Editor, PortableId};
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_RETENTION_MS,
    GalleryAccessState, GalleryEntryId, GalleryRef,
};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "capy-gallery-host-{label}-{}",
        PortableId::random()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_package_bytes(size: [u32; 2], color: [u8; 4]) -> Vec<u8> {
    let document = Document::new(
        PortableId::random(),
        size[0],
        size[1],
        DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    let capture = Editor::new(document).capture(1, Default::default()).unwrap();
    let pixels: Arc<[u8]> = color.into_iter().cycle().take(4 * 4 * 4).collect::<Vec<_>>().into();
    let preview = Preview::from_rgba([4, 4], pixels).unwrap();
    let captured = CapturedPreview {
        checkpoint: capture.checkpoint,
        context: capture
            .artwork
            .outputs
            .get(capture.artwork.default_output)
            .unwrap()
            .context
            .clone(),
        preview,
    };
    let cancel = AtomicBool::new(false);
    let prepared = PreparedPackage::prepare(&capture, Some(captured), &cancel).unwrap();
    let mut out = Vec::new();
    prepared.write(&mut out, &cancel).unwrap();
    out
}

fn make_backend(root: &Path, fallback: Option<&Path>, cache: &Path) -> NativeGalleryBackend {
    let mut roots = vec![GalleryFolderRoot {
        id: FolderId::primary(),
        role: FolderRole::Primary,
        kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
        path: root.to_path_buf(),
        access_override: None,
    }];
    if let Some(fb) = fallback {
        roots.push(GalleryFolderRoot {
            id: FolderId::fallback(),
            role: FolderRole::Fallback,
            kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
            path: fb.to_path_buf(),
            access_override: None,
        });
    }
    NativeGalleryBackend::new(roots, ThumbnailCache::new(cache.to_path_buf()))
}

#[test]
fn native_backend_crud_stacks_trash_restore_and_move_to_primary() {
    let dir = temp_dir("crud");
    let primary = dir.join("primary");
    let fallback = dir.join("fallback");
    let cache = dir.join("cache");
    let backend = make_backend(&primary, Some(&fallback), &cache);

    let initial = backend.list(1_000).unwrap();
    assert!(initial.entries.is_empty());
    assert_eq!(initial.folders.len(), 2);
    assert_eq!(initial.folders[0].access, GalleryAccessState::Ready);
    assert_eq!(initial.folders[1].access, GalleryAccessState::Ready);
    assert!(!primary.exists(), "listing an empty folder must not write to disk");

    let pkg_a = sample_package_bytes([1200, 800], [200, 40, 20, 255]);
    let pkg_b = sample_package_bytes([640, 480], [20, 120, 220, 128]);
    let target_a = backend.create_unique_entry(&FolderId::primary(), None, "Harbour").unwrap();
    let saved_a = backend
        .write_package(&target_a, None, "Desktop", &mut |w| {
            w.write_all(&pkg_a).map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(saved_a.name, "Harbour");
    assert!(saved_a.conflict_copy.is_none());

    let dup_a = backend.duplicate_drawing(&saved_a.id, &FolderId::primary()).unwrap();
    assert_eq!(dup_a.entry.0, "Harbour 2.capy");

    let renamed = backend.rename_drawing(&dup_a, "Harbour Dawn").unwrap();
    assert_eq!(renamed.entry.0, "Harbour Dawn.capy");

    let stacked = backend.move_to_stack(&[saved_a.id.clone(), renamed.clone()], "Seascapes").unwrap();
    assert_eq!(stacked.len(), 2);
    assert_eq!(stacked[0].1.entry.0, "Seascapes/Harbour.capy");
    assert_eq!(stacked[1].1.entry.0, "Seascapes/Harbour Dawn.capy");

    let renamed_stack = backend.rename_stack("Seascapes", "Ocean").unwrap();
    assert_eq!(renamed_stack.len(), 2);
    assert!(primary.join("Ocean").is_dir());
    assert!(!primary.join("Seascapes").exists());

    let ocean_a = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Ocean/Harbour.capy").unwrap(),
    };
    let ocean_b = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Ocean/Harbour Dawn.capy").unwrap(),
    };

    let unstacked = backend.unstack(std::slice::from_ref(&ocean_a)).unwrap();
    assert_eq!(unstacked[0].1.entry.0, "Harbour.capy");

    let listing = backend.list(2_000).unwrap();
    assert_eq!(listing.entries.len(), 2);
    let root_entry = listing.entries.iter().find(|e| e.drawing.name == "Harbour").unwrap();
    assert_eq!(root_entry.drawing.canvas_size, Some([1200, 800]));
    assert_eq!(root_entry.drawing.stack, None);

    let trashed = backend.move_to_trash(std::slice::from_ref(&ocean_b), 5_000).unwrap();
    assert!(trashed[0].1.entry.0.starts_with(&format!("{GALLERY_TRASH_DIR}/")));
    assert!(!primary.join("Ocean").exists(), "empty stack dir pruned after moving last drawing");

    let listed_trashed = backend.list(6_000).unwrap();
    let trash_item = listed_trashed
        .entries
        .iter()
        .find(|e| e.drawing.deleted_ms.is_some())
        .unwrap();
    assert_eq!(trash_item.drawing.deleted_ms, Some(5_000));
    assert_eq!(trash_item.drawing.original_stack.as_deref(), Some("Ocean"));

    let restored = backend.restore_from_trash(std::slice::from_ref(&trashed[0].1)).unwrap();
    assert_eq!(restored[0].1.entry.0, "Ocean/Harbour Dawn.capy");

    let fb_entry = backend.create_unique_entry(&FolderId::fallback(), None, "Harbour").unwrap();
    backend
        .write_package(&fb_entry, None, "Desktop", &mut |w| {
            w.write_all(&pkg_b).map_err(|e| e.to_string())
        })
        .unwrap();
    let merged = backend.list(7_000).unwrap();
    assert_eq!(merged.folders.len(), 2, "non-empty fallback folder merges into listing");
    let fb_listed = merged.entries.iter().find(|e| e.drawing.id == fb_entry).unwrap();
    assert!(fb_listed.drawing.on_this_device);

    let moved_primary = backend.move_to_primary(std::slice::from_ref(&fb_entry)).unwrap();
    assert_eq!(moved_primary[0].1.folder, FolderId::primary());
    assert_eq!(moved_primary[0].1.entry.0, "Harbour 2.capy");

    let after_move = backend.list(8_000).unwrap();
    assert!(!after_move.entries.iter().any(|e| e.drawing.on_this_device));

    let thumb = backend
        .read_thumbnail(
            &moved_primary[0].1,
            after_move.entries.iter().find(|e| e.drawing.id == moved_primary[0].1).unwrap().drawing.modified_ms,
            after_move.entries.iter().find(|e| e.drawing.id == moved_primary[0].1).unwrap().drawing.bytes,
        )
        .unwrap()
        .unwrap();
    assert_eq!((thumb.width, thumb.height), (4, 4));
    assert_eq!(&thumb.rgba[..4], &[10, 60, 110, 128], "preview pixels are premultiplied RGBA8");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_is_a_new_drawing_with_the_same_layers_and_pixels() {
    let dir = temp_dir("duplicate-identity");
    let backend = make_backend(&dir.join("primary"), None, &dir.join("cache"));
    let bytes = sample_package_bytes([320, 200], [200, 40, 20, 255]);
    let target = backend.create_unique_entry(&FolderId::primary(), None, "Harbour").unwrap();
    let saved = backend
        .write_package(&target, None, "Desktop", &mut |w| w.write_all(&bytes).map_err(|e| e.to_string()))
        .unwrap();
    let copy = backend.duplicate_drawing(&saved.id, &FolderId::primary()).unwrap();

    let cancel = AtomicBool::new(false);
    let open = |id: &GalleryRef| {
        let bytes = fs::read(backend.open_path(id).unwrap()).unwrap();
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
    let (original, mut duplicate) = (open(&saved.id), open(&copy));
    assert_ne!(duplicate.id, original.id, "a duplicate is a new drawing");
    duplicate.id = original.id;
    assert!(package(&duplicate) == package(&original), "a duplicate keeps every layer and pixel");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_backend_creates_conflict_copy_and_expires_old_trash() {
    let dir = temp_dir("conflict-trash");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    let backend = make_backend(&primary, None, &cache);

    let pkg_v1 = sample_package_bytes([800, 600], [10, 20, 30, 255]);
    let pkg_v2 = sample_package_bytes([800, 600], [40, 50, 60, 255]);
    let pkg_v3 = sample_package_bytes([800, 600], [70, 80, 90, 255]);
    let id = backend.create_unique_entry(&FolderId::primary(), None, "Sketch").unwrap();
    let saved = backend
        .write_package(&id, None, "Linux", &mut |w| w.write_all(&pkg_v1).map_err(|e| e.to_string()))
        .unwrap();

    fs::write(saved.local_path.as_ref().unwrap(), &pkg_v2).unwrap();
    let observed = backend.observe_file(&id, Some(&saved.fingerprint));
    assert!(matches!(observed, FileObservation::Present(fp) if fp != saved.fingerprint));

    let conflict_saved = backend
        .write_package(&id, Some(&saved.fingerprint), "Linux", &mut |w| {
            w.write_all(&pkg_v3).map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(conflict_saved.conflict_copy.as_deref(), Some("Sketch (Linux)"));
    assert_eq!(fs::read(saved.local_path.as_ref().unwrap()).unwrap(), pkg_v2);
    assert_eq!(fs::read(conflict_saved.local_path.as_ref().unwrap()).unwrap(), pkg_v3);

    let trashed = backend.move_to_trash(std::slice::from_ref(&id), 1_000).unwrap();
    assert_eq!(backend.list(1_000 + GALLERY_TRASH_RETENTION_MS - 1).unwrap().entries.len(), 2);
    let after_expiry = backend.list(1_000 + GALLERY_TRASH_RETENTION_MS).unwrap();
    assert_eq!(after_expiry.entries.len(), 1);
    assert!(!primary.join(&trashed[0].1.entry.0).exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_backend_never_opens_evicted_cloud_files_and_serves_cached_thumbnail() {
    let dir = temp_dir("cloud-evicted");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    let evicted = Arc::new(AtomicBool::new(false));
    let evicted_flag = evicted.clone();
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_count = probe_calls.clone();

    let backend = make_backend(&primary, None, &cache).with_cloud_probe(Arc::new(move |_| {
        probe_count.fetch_add(1, Ordering::Relaxed);
        if evicted_flag.load(Ordering::Acquire) {
            CloudState::Evicted
        } else {
            CloudState::Local
        }
    }));

    let pkg = sample_package_bytes([1024, 768], [250, 100, 50, 255]);
    let id = backend.create_unique_entry(&FolderId::primary(), None, "CloudArt").unwrap();
    let saved = backend
        .write_package(&id, None, "Desktop", &mut |w| w.write_all(&pkg).map_err(|e| e.to_string()))
        .unwrap();

    let first_list = backend.list(100).unwrap();
    assert_eq!(first_list.entries[0].drawing.canvas_size, Some([1024, 768]));

    fs::write(saved.local_path.as_ref().unwrap(), b"not-a-zip-evicted-stub").unwrap();
    evicted.store(true, Ordering::Release);

    let second_list = backend.list(200).unwrap();
    assert_eq!(second_list.entries[0].drawing.cloud, CloudState::Evicted);
    assert_eq!(second_list.entries[0].drawing.canvas_size, Some([1024, 768]));
    let cached_thumb = backend.read_thumbnail(&id, 999, 123).unwrap();
    assert!(cached_thumb.is_some(), "evicted file must serve last cached thumbnail without opening");
    assert!(backend.read_summary(&id).is_err());
    assert!(probe_calls.load(Ordering::Relaxed) >= 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_backend_detects_directory_stamp_changes_and_ignores_nested_subfolders() {
    let dir = temp_dir("stamp-depth");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    fs::create_dir_all(primary.join("StackA/TooDeep")).unwrap();
    let pkg = sample_package_bytes([512, 512], [12, 34, 56, 255]);
    fs::write(primary.join("StackA/TooDeep/Ignored.capy"), &pkg).unwrap();
    fs::write(primary.join("StackA/Visible.capy"), &pkg).unwrap();

    let backend = make_backend(&primary, None, &cache);
    let stamp_before = backend.directory_stamp();
    let listed = backend.list(1_000).unwrap();
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].drawing.name, "Visible");
    assert!(primary.join("StackA/TooDeep/Ignored.capy").exists(), "deep subfolders are untouched");

    fs::write(primary.join("External.capy"), &pkg).unwrap();
    let stamp_after = backend.directory_stamp();
    assert_ne!(stamp_before, stamp_after);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn thumbnail_cache_evicts_over_entry_and_byte_limits() {
    let dir = temp_dir("thumb-evict");
    let pixels: Arc<[u8]> = vec![255u8; 16 * 16 * 4].into();
    let png = Preview::from_rgba([16, 16], pixels).unwrap().encoded().to_vec();
    let cache = ThumbnailCache::with_limits(dir.clone(), (png.len() as u64 + 64) * 2, 2);

    let id = |name: &str| GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new(name).unwrap(),
    };
    cache.put(&id("a.capy"), 1, 100, Some([100, 100]), &png).unwrap();
    cache.put(&id("b.capy"), 2, 100, Some([100, 100]), &png).unwrap();
    cache.put(&id("c.capy"), 3, 100, Some([100, 100]), &png).unwrap();

    let remaining = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("thumb"))
        .count();
    assert_eq!(remaining, 2);
    assert!(cache.get_exact(&id("c.capy"), 3, 100).is_some());

    cache.invalidate(&id("c.capy"));
    assert!(cache.get_exact(&id("c.capy"), 3, 100).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn trash_never_purges_unrecorded_or_unreadable_index_files_by_mtime_and_records_before_move() {
    use layer_ui::gallery::GALLERY_TRASH_META_FILE;
    use std::time::{Duration, UNIX_EPOCH};

    let sixty_days_ms = 60 * 24 * 60 * 60 * 1000;
    let old_mtime_ms = 1_000_000_u64;
    let now_ms = old_mtime_ms + sixty_days_ms;
    let pkg = sample_package_bytes([512, 512], [20, 40, 60, 255]);

    let dir_no_index = temp_dir("trash-no-index");
    let primary = dir_no_index.join("primary");
    let cache = dir_no_index.join("cache");
    let trash_dir = primary.join(GALLERY_TRASH_DIR);
    fs::create_dir_all(&trash_dir).unwrap();
    let old_file = trash_dir.join("Old.capy");
    fs::write(&old_file, &pkg).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(old_mtime_ms))
        .unwrap();

    let backend = make_backend(&primary, None, &cache);
    let first = backend.list(now_ms).unwrap();
    assert_eq!(first.entries.len(), 1);
    assert_eq!(first.entries[0].drawing.deleted_ms, Some(now_ms));
    assert!(old_file.exists());

    let second = backend.list(now_ms + 5_000).unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.entries[0].drawing.deleted_ms, Some(now_ms));
    assert!(old_file.exists());

    let expired = backend.list(now_ms + GALLERY_TRASH_RETENTION_MS).unwrap();
    assert!(expired.entries.is_empty());
    assert!(!old_file.exists());
    let _ = fs::remove_dir_all(&dir_no_index);

    let dir_corrupt = temp_dir("trash-corrupt-index");
    let primary = dir_corrupt.join("primary");
    let cache = dir_corrupt.join("cache");
    let trash_dir = primary.join(GALLERY_TRASH_DIR);
    fs::create_dir_all(&trash_dir).unwrap();
    let old_file = trash_dir.join("Old.capy");
    fs::write(&old_file, &pkg).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(old_mtime_ms))
        .unwrap();
    fs::write(trash_dir.join(GALLERY_TRASH_META_FILE), b"{not valid json").unwrap();

    let backend = make_backend(&primary, None, &cache);
    let first = backend.list(now_ms).unwrap();
    assert_eq!(first.entries.len(), 1);
    assert!(old_file.exists());
    let second = backend.list(now_ms + sixty_days_ms).unwrap();
    assert_eq!(second.entries.len(), 1);
    assert!(old_file.exists());

    let live_path = primary.join("KeepMe.capy");
    fs::write(&live_path, &pkg).unwrap();
    let live_ref = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("KeepMe.capy").unwrap(),
    };
    assert!(
        backend.move_to_trash(&[live_ref], now_ms).is_err(),
        "move_to_trash must fail if trash index cannot be loaded or written"
    );
    assert!(live_path.exists(), "source file must remain untouched when trash record fails");
    let _ = fs::remove_dir_all(&dir_corrupt);

    let dir_blocked = temp_dir("trash-blocked-meta");
    let primary = dir_blocked.join("primary");
    let cache = dir_blocked.join("cache");
    let trash_dir = primary.join(GALLERY_TRASH_DIR);
    fs::create_dir_all(trash_dir.join(GALLERY_TRASH_META_FILE)).unwrap();
    let live_path = primary.join("Untouched.capy");
    fs::write(&live_path, &pkg).unwrap();
    let live_ref = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Untouched.capy").unwrap(),
    };
    let backend = make_backend(&primary, None, &cache);
    assert!(backend.move_to_trash(&[live_ref], now_ms).is_err());
    assert!(live_path.exists());
    let _ = fs::remove_dir_all(&dir_blocked);

    let dir_oversized = temp_dir("trash-oversized-meta");
    let primary = dir_oversized.join("primary");
    let cache = dir_oversized.join("cache");
    let trash_dir = primary.join(GALLERY_TRASH_DIR);
    fs::create_dir_all(&trash_dir).unwrap();
    let old_file = trash_dir.join("Old.capy");
    fs::write(&old_file, &pkg).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(old_mtime_ms))
        .unwrap();
    let oversized_meta = fs::File::create(trash_dir.join(GALLERY_TRASH_META_FILE)).unwrap();
    oversized_meta.set_len(4 * 1024 * 1024 + 1).unwrap();
    let backend = make_backend(&primary, None, &cache);
    assert_eq!(backend.list(now_ms).unwrap().entries.len(), 1);
    assert!(old_file.exists());
    let _ = fs::remove_dir_all(&dir_oversized);
}

#[test]
fn case_only_rename_never_overwrites_distinct_case_variant() {
    let dir = temp_dir("case-rename");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    fs::create_dir_all(&primary).unwrap();
    let lower_bytes = sample_package_bytes([300, 200], [10, 20, 30, 255]);
    let upper_bytes = sample_package_bytes([400, 300], [200, 150, 100, 255]);
    let lower_path = primary.join("cat.capy");
    let upper_path = primary.join("Cat.capy");
    fs::write(&lower_path, &lower_bytes).unwrap();
    fs::write(&upper_path, &upper_bytes).unwrap();

    let case_sensitive = !layer_core::atomic_file::is_same_file(&lower_path, &upper_path).unwrap();
    let backend = make_backend(&primary, None, &cache);
    let lower_ref = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("cat.capy").unwrap(),
    };
    if case_sensitive {
        let err = backend.rename_drawing(&lower_ref, "Cat").unwrap_err();
        assert!(matches!(err, GalleryBackendError::AlreadyExists(_)));
        assert_eq!(fs::read(&lower_path).unwrap(), lower_bytes);
        assert_eq!(fs::read(&upper_path).unwrap(), upper_bytes);

        let direct_err = layer_core::atomic_file::rename_no_replace(&lower_path, &upper_path).unwrap_err();
        assert_eq!(direct_err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&lower_path).unwrap(), lower_bytes);
        assert_eq!(fs::read(&upper_path).unwrap(), upper_bytes);

        fs::remove_file(&upper_path).unwrap();
    }
    let renamed = backend.rename_drawing(&lower_ref, "Cat").unwrap();
    assert_eq!(renamed.entry.0, "Cat.capy");
    assert_eq!(fs::read(&upper_path).unwrap(), lower_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_destination_never_gets_overwritten_on_move_duplicate_restore_import_or_conflict() {
    let dir = temp_dir("noreplace-races");
    let primary = dir.join("primary");
    let cache = dir.join("cache");
    let external = dir.join("external");
    fs::create_dir_all(&primary).unwrap();
    fs::create_dir_all(&external).unwrap();
    let backend = make_backend(&primary, None, &cache);

    let keep_bytes = sample_package_bytes([256, 256], [250, 10, 10, 255]);
    let moving_bytes = sample_package_bytes([512, 512], [10, 250, 10, 255]);

    fs::create_dir_all(primary.join("Studies")).unwrap();
    fs::write(primary.join("Studies/Harbour.capy"), &keep_bytes).unwrap();
    fs::write(primary.join("Harbour.capy"), &moving_bytes).unwrap();
    let root_harbour = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Harbour.capy").unwrap(),
    };
    let moved = backend
        .move_to_stack_with_seed(&[root_harbour], "Studies", Some(Vec::new()))
        .unwrap();
    assert_eq!(moved[0].1.entry.0, "Studies/Harbour 2.capy");
    assert_eq!(fs::read(primary.join("Studies/Harbour.capy")).unwrap(), keep_bytes);
    assert_eq!(fs::read(primary.join("Studies/Harbour 2.capy")).unwrap(), moving_bytes);

    fs::write(primary.join("Harbour 2.capy"), &keep_bytes).unwrap();
    let unstacked = backend
        .unstack_with_seed(std::slice::from_ref(&moved[0].1), Some(Vec::new()))
        .unwrap();
    assert_eq!(unstacked[0].1.entry.0, "Harbour 2 2.capy");
    assert_eq!(fs::read(primary.join("Harbour 2.capy")).unwrap(), keep_bytes);
    assert_eq!(fs::read(primary.join("Harbour 2 2.capy")).unwrap(), moving_bytes);

    fs::write(primary.join("Solo.capy"), &moving_bytes).unwrap();
    fs::write(primary.join("Solo 2.capy"), &keep_bytes).unwrap();
    let solo_ref = GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Solo.capy").unwrap(),
    };
    let duplicated = backend
        .duplicate_drawing_with_seed(&solo_ref, &FolderId::primary(), Some(vec!["Solo".into()]))
        .unwrap();
    assert_eq!(duplicated.entry.0, "Solo 3.capy");
    assert_eq!(fs::read(primary.join("Solo 2.capy")).unwrap(), keep_bytes);
    assert_eq!(backend.read_summary(&duplicated).unwrap().canvas_size, Some([512, 512]));

    let trashed = backend
        .move_to_trash(std::slice::from_ref(&solo_ref), 10_000)
        .unwrap();
    fs::write(primary.join("Solo.capy"), &keep_bytes).unwrap();
    let restored = backend
        .restore_from_trash_with_seed(&[trashed[0].1.clone()], Some(Vec::new()))
        .unwrap();
    assert_eq!(restored[0].1.entry.0, "Solo 4.capy");
    assert_eq!(fs::read(primary.join("Solo.capy")).unwrap(), keep_bytes);
    assert_eq!(fs::read(primary.join("Solo 4.capy")).unwrap(), moving_bytes);

    let import_src = external.join("Imported.capy");
    fs::write(&import_src, &moving_bytes).unwrap();
    fs::write(primary.join("Imported.capy"), &keep_bytes).unwrap();
    let imported = backend
        .import_file_with_seed(&FolderId::primary(), &import_src, "Imported", None, Some(Vec::new()))
        .unwrap();
    assert_eq!(imported.entry.0, "Imported 2.capy");
    assert_eq!(fs::read(primary.join("Imported.capy")).unwrap(), keep_bytes);
    assert_eq!(fs::read(primary.join("Imported 2.capy")).unwrap(), moving_bytes);

    let sketch_id = backend.create_unique_entry(&FolderId::primary(), None, "Sketch").unwrap();
    let v1 = sample_package_bytes([400, 400], [1, 2, 3, 255]);
    let v2 = sample_package_bytes([400, 400], [4, 5, 6, 255]);
    let v3 = sample_package_bytes([400, 400], [7, 8, 9, 255]);
    let raced_conflict = sample_package_bytes([400, 400], [99, 88, 77, 255]);
    let saved = backend
        .write_package(&sketch_id, None, "Linux", &mut |w| {
            w.write_all(&v1).map_err(|e| e.to_string())
        })
        .unwrap();
    fs::write(saved.local_path.as_ref().unwrap(), &v2).unwrap();
    let raced_path = primary.join("Sketch (Linux).capy");
    let raced_once = AtomicBool::new(false);
    let conflict = backend
        .write_package(&sketch_id, Some(&saved.fingerprint), "Linux", &mut |w| {
            if !raced_once.swap(true, Ordering::AcqRel) {
                fs::write(&raced_path, &raced_conflict).unwrap();
            }
            w.write_all(&v3).map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(conflict.conflict_copy.as_deref(), Some("Sketch (Linux) 2"));
    assert_eq!(fs::read(saved.local_path.as_ref().unwrap()).unwrap(), v2);
    assert_eq!(fs::read(&raced_path).unwrap(), raced_conflict);
    assert_eq!(fs::read(conflict.local_path.as_ref().unwrap()).unwrap(), v3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn blocked_or_unwritable_primary_never_writes_and_routes_duplicate_and_import_to_fallback() {
    let dir = temp_dir("blocked-primary");
    let blocked_primary = dir.join("sandbox-tmpfs-docs");
    let fallback = dir.join("fallback");
    let external = dir.join("external");
    let cache = dir.join("cache");
    fs::create_dir_all(&external).unwrap();

    let backend = NativeGalleryBackend::new(
        vec![
            GalleryFolderRoot {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                path: blocked_primary.clone(),
                access_override: Some(GalleryAccessState::Unreachable),
            },
            GalleryFolderRoot {
                id: FolderId::fallback(),
                role: FolderRole::Fallback,
                kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                path: fallback.clone(),
                access_override: None,
            },
        ],
        ThumbnailCache::new(cache.clone()),
    );

    let listing = backend.list(1_000).unwrap();
    assert_eq!(listing.folders.len(), 2);
    assert_eq!(listing.folders[0].access, GalleryAccessState::Unreachable);
    assert_eq!(listing.folders[1].access, GalleryAccessState::Ready);
    assert!(backend.local_watch_roots().iter().all(|p| p != &blocked_primary));
    assert!(backend.create_unique_entry(&FolderId::primary(), None, "Nope").is_err());
    assert!(!blocked_primary.exists());

    let pkg = sample_package_bytes([512, 512], [30, 140, 200, 255]);
    let src_file = external.join("Imported.capy");
    fs::write(&src_file, &pkg).unwrap();
    let imported = backend
        .import_file(&FolderId::fallback(), &src_file, "Imported", None)
        .unwrap();
    assert_eq!(imported.folder, FolderId::fallback());
    let dup = backend.duplicate_drawing(&imported, &FolderId::fallback()).unwrap();
    assert_eq!(dup.folder, FolderId::fallback());
    assert!(!blocked_primary.exists(), "blocked primary path must never be created or written");

    let after = backend.list(2_000).unwrap();
    assert_eq!(after.entries.len(), 2);
    assert!(after.entries.iter().all(|e| e.drawing.on_this_device));

    #[cfg(unix)]
    {
        let foreign = Path::new("/usr");
        if foreign.is_dir() && !layer_core::atomic_file::can_write_dir(foreign) {
            let ro_backend = make_backend(foreign, Some(&fallback), &cache);
            let ro_listing = ro_backend.list(3_000).unwrap();
            assert_eq!(ro_listing.folders[0].access, GalleryAccessState::ReadOnly);
        }
    }

    let _ = fs::remove_dir_all(&dir);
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
            kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
            path: gallery_root.clone(),
            access_override: None,
        }],
        ThumbnailCache::new(cache.clone()),
    );

    let initial = backend.list(1_000).unwrap();
    assert_eq!(initial.folders[0].access, GalleryAccessState::Ready);
    assert!(initial.entries.is_empty());

    let pkg_a = sample_package_bytes([96, 96], [220, 40, 40, 255]);
    let pkg_b = sample_package_bytes([96, 96], [40, 90, 220, 255]);
    let src_a = external.join("HeroPoster.capy");
    fs::write(&src_a, &pkg_a).unwrap();
    backend.import_file(&FolderId::primary(), &src_a, "HeroPoster", None).unwrap();

    let mid = backend.list(2_000).unwrap();
    assert_eq!(mid.folders[0].access, GalleryAccessState::Ready);
    assert_eq!(mid.entries.len(), 1);
    assert_eq!(mid.entries[0].drawing.name, "HeroPoster");

    let target_b = backend.create_unique_entry(&FolderId::primary(), None, "CleanStudy").unwrap();
    backend
        .write_package(&target_b, None, "Desktop", &mut |w| {
            w.write_all(&pkg_b).map_err(|e| e.to_string())
        })
        .unwrap();

    let after = backend.list(3_000).unwrap();
    assert_eq!(after.folders[0].access, GalleryAccessState::Ready);
    assert_eq!(after.entries.len(), 2);

    let file_blocker = dir.join("not-a-dir");
    fs::write(&file_blocker, b"file").unwrap();
    let blocked = NativeGalleryBackend::new(
        vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
            path: file_blocker.join("nested").join("gallery"),
            access_override: None,
        }],
        ThumbnailCache::new(cache),
    );
    assert_eq!(blocked.list(4_000).unwrap().folders[0].access, GalleryAccessState::Unreachable);

    let _ = fs::remove_dir_all(&dir);
}
