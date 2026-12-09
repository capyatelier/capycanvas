use super::*;

#[test]
fn bounded_memory_crosses_chunks_without_retaining_the_archive() {
    let mut first = vec![7; MAX_RANGE_BYTES];
    first[MAX_RANGE_BYTES - 1] = 3;
    let backing = ImmutableBacking::new(Arc::new(ChunkedBytes::new(vec![first.into(), Arc::from([4, 5])]).unwrap())).unwrap();
    let RangeState::Ready(bytes) = backing.poll((MAX_RANGE_BYTES - 1) as u64, 3).unwrap() else { panic!() };
    assert_eq!(&*bytes, &[3, 4, 5]);
    assert_eq!(bytes.retained_bytes(), 3);
    let cancel = AtomicBool::new(false);
    let mut reader = BackingReader::new(&backing, &cancel);
    assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap(), MAX_RANGE_BYTES as u64);
    let mut bytes = [0; 3];
    assert_eq!(reader.read(&mut bytes).unwrap(), 2);
    assert_eq!(&bytes[..2], &[4, 5]);
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(reader.read(&mut bytes).unwrap_err().kind(), io::ErrorKind::Other);
    cancel.store(false, Ordering::Relaxed);
    reader.seek(SeekFrom::Start(0)).unwrap();
    assert_eq!(reader.read(&mut bytes).unwrap(), 3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn private_spool_survives_the_provider_without_leaving_a_file() {
    use crate::package::spool::{BoundedSpool, SPOOL_CHUNK_BYTES, SpoolDestination};
    use crate::package::storage_budget::{StorageBudget, storage_facts_for_path};

    let spool_temp = |input: &mut dyn Read, dir: &std::path::Path, limit: u64, cancelled: &AtomicBool| {
        BoundedSpool::new(
            SpoolDestination::Temporary { directory: dir, prefix: "package" },
            limit,
            SPOOL_CHUNK_BYTES,
            StorageBudget::default(),
            storage_facts_for_path,
        )
        .map_err(|e| e.to_string())?
        .copy(input, cancelled)
        .map_err(|e| e.to_string())?
        .into_backing()
    };

    let path = std::env::temp_dir().join(format!("capy-spool-test-{}", crate::authored::PortableId::random()));
    std::fs::create_dir(&path).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut input = io::Cursor::new(vec![3; MAX_RANGE_BYTES + 1]);
    let backing = spool_temp(&mut input, &path, (MAX_RANGE_BYTES + 1) as u64, &cancelled).unwrap();
    drop(input);
    let retained = backing.clone();
    drop(backing);
    let source=retained.read_source().expect("spooled packages use positional cached reads");
    let bytes=source.wait_on_worker(MAX_RANGE_BYTES as u64,1).unwrap().into_arc();
    drop(source);
    assert_eq!(&*bytes, &[3]);
    let mut reader=BackingReader::new(&retained,&cancelled);let mut header=[0;8];
    reader.read_exact(&mut header).unwrap();assert_eq!(header,[3;8]);
    reader.seek(SeekFrom::End(-3)).unwrap();let mut tail=Vec::new();reader.read_to_end(&mut tail).unwrap();assert_eq!(tail,[3;3]);
    #[cfg(unix)]
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    drop(retained);
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    assert_eq!(&*bytes, &[3]);
    assert!(spool_temp(&mut io::Cursor::new([1, 2]), &path, 1, &cancelled).is_err());
    cancelled.store(true, Ordering::Relaxed);
    assert!(spool_temp(&mut io::Cursor::new([1]), &path, 1, &cancelled).is_err());
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    std::fs::remove_dir(path).unwrap();
}
