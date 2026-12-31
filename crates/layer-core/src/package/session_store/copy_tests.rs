use super::{tests::*, *};
use crate::{Document, DocumentNames, Editor, authored::*, color::{ColorProfile, SampleDepth, source::*}, package::codec::{self, OpenOutcome, PreparedPackage}, raster::*};
use std::fs;

const MIB: u64 = 1024 * 1024;
const TWO_PAGES: u64 = 2 * 65536 + 32768;
const FIVE_PAGES: u64 = 5 * 65536 + 32768;
static NEVER: AtomicBool = AtomicBool::new(false);
const LOST_TILE: CopyOffer = CopyOffer { blank: 1, damaged: true, ..NEWEST };
fn lost_steps(undo: usize, redo: usize) -> CopyOffer {
    let lost = |total| Steps { kept: 0, total };
    CopyOffer { undo: lost(undo), redo: lost(redo), damaged: true, ..NEWEST }
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for path in fs::read_dir(root).unwrap().map(|entry| entry.unwrap().path()) {
        if path.is_dir() { found.extend(files(&path)); } else if path.file_name().unwrap() != ".lock" { found.insert(path.clone(), fs::read(&path).unwrap()); }
    }
    found
}
fn open(directory: &Directory) -> SessionStore { SessionStore::open(&directory.0).wait().unwrap() }
fn whole(store: &mut SessionStore) -> Editor { store.load(ProjectLimits::default(), &NEVER).wait().unwrap().unwrap().editor }
fn painted(marker: u32) -> (Editor, SourceTarget) {
    let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
    let target = document.working.target.unwrap();
    *document.target_raster_mut(target).unwrap() = tile_revision(marker);
    (Editor::new(document), target)
}
fn paint(editor: &mut Editor, target: SourceTarget, marker: u32) { editor.perform(crate::Edit::SetRaster { target, revision: tile_revision(marker) }).unwrap(); }
fn tag(editor: &Editor) -> u32 { u32::from_le_bytes(tile_tag(editor)) }
fn first_tile(raster: &RasterRevision) -> Arc<TileBlob> { raster.wait_data().unwrap().tiles.values().next().unwrap().wait_backing().unwrap().clone() }
fn strokes(document: &Document) -> Arc<TileBlob> { first_tile(&document.artwork.paint.iter().next().unwrap().2.raster) }
fn place(store: &SessionStore, tile: &TileBlob) -> (PathBuf, usize) {
    let range = store.index[&tile.resource_id()].location.range();
    (store.pack_path(range.pack.id), range.offset as usize)
}
fn damage((pack, offset): &(PathBuf, usize)) {
    let mut bytes = fs::read(pack).unwrap();
    bytes[*offset] ^= 0xff;
    fs::write(pack, bytes).unwrap();
}

fn tight(free: u64) -> crate::MemoryBudget {
    let budget = limited(1024 * MIB);
    warm_cache(&budget, free, Reclaim::Declines);
    budget
}

#[test]
fn a_shorter_copy_leaves_every_step_of_the_drawing_it_came_from() {
    bounded(|| {
        let [original, separate] = [(); 2].map(|()| Directory::new());
        let mut store = open(&original);
        let mut live = selection_editor(256, limited(1024 * MIB), (0..=5).map(|step| one_page_mask(256, step)));
        for _ in 0..2 { assert!(live.undo().unwrap()); }
        save(&mut store, &live);
        drop((live, store));
        let kept = files(&original.0);
        let mut store = open(&original);
        let offer = store.load_with_budget(ProjectLimits::default(), &NEVER, tight(TWO_PAGES)).wait().err().unwrap().copy.unwrap();
        assert_eq!(offer, CopyOffer { undo: Steps { kept: 1, total: 3 }, redo: Steps { kept: 0, total: 2 }, ..NEWEST });
        let mut copy = agree(&mut store, &offer, &NEVER, tight(TWO_PAGES)).unwrap().editor;
        assert_eq!(selected(&copy), one_page_mask(256, 3), "the newest picture");
        let mut copies = open(&separate);
        for step in 9..=10 { select(&mut copy, one_page_mask(256, step)); save(&mut copies, &copy); }
        copies.collect_garbage().wait().unwrap();
        drop((copy, copies, store));
        assert_eq!(files(&original.0), kept, "a copy wrote to the original");
        let steps = |numbers: std::ops::RangeInclusive<usize>| numbers.map(|step| one_page_mask(256, step)).collect::<Vec<_>>();
        let mut store = open(&original);
        let mut opened = store.load_with_budget(ProjectLimits::default(), &NEVER, limited(1024 * MIB)).wait().unwrap().unwrap().editor;
        assert_eq!(walk(&mut opened, true, selected), steps(3..=5));
        assert_eq!(walk(&mut opened, false, selected).into_iter().rev().collect::<Vec<_>>(), steps(0..=5));
        let mut copied = whole(&mut open(&separate));
        assert_eq!(walk(&mut copied, false, selected)[..2], [one_page_mask(256, 10), one_page_mask(256, 9)]);
    });
}

#[test]
fn damage_in_an_old_step_never_costs_the_newest_strokes() {
    for cut in [false, true] {
        let directory = Directory::new();
        let mut store = open(&directory);
        let (mut editor, target) = painted(1);
        save(&mut store, &editor);
        let written = store.append.unwrap().1;
        paint(&mut editor, target, 2);
        let step = strokes(editor.document());
        save(&mut store, &editor);
        let step = place(&store, &step);
        let lost = if cut { editor.undo().unwrap(); lost_steps(0, 1) } else { paint(&mut editor, target, 3); lost_steps(2, 0) };
        save(&mut store, &editor);
        let newest = tag(&editor);
        if cut { fs::OpenOptions::new().write(true).open(store.pack_path(store.append.unwrap().0)).unwrap().set_len(written).unwrap(); } else { damage(&step); }
        drop((editor, store));
        let (offer, copy) = offered(&mut open(&directory));
        assert_eq!((offer, tag(&copy.editor)), (lost, newest), "cut {cut}");
        assert!(!copy.editor.can_undo() && !copy.editor.can_redo());
    }
}

#[test]
fn reading_a_drawing_never_changes_its_store() {
    let directory = Directory::new();
    let step = {
        let mut store = open(&directory);
        let (mut editor, target) = painted(1);
        let step = strokes(editor.document());
        paint(&mut editor, target, 2);
        save(&mut store, &editor);
        place(&store, &step)
    };
    let orphan = directory.0.join("packs").join(format!("{}.bin", PortableId::random()));
    fs::write(&orphan, b"left behind by a crash").unwrap();
    let sound = files(&directory.0);
    damage(&step);
    let before = files(&directory.0);
    let mut store = open(&directory);
    let (offer, copy) = offered(&mut store);
    assert_eq!(offer, lost_steps(1, 0));
    drop((copy, store));
    assert_eq!(files(&directory.0), before, "reading a refused drawing changed its store");
    damage(&step);
    let mut store = open(&directory);
    let mut opened = whole(&mut store);
    assert_eq!(files(&directory.0), sound, "reading a whole drawing changed its store");
    assert_eq!(walk(&mut opened, false, tag), [2, 1]);
    save(&mut store, &opened);
    assert!(!orphan.exists(), "packs no checkpoint names are collected by the first checkpoint");
}

#[test]
fn a_copy_is_made_only_of_what_was_agreed() {
    let directory = Directory::new();
    let mut store = open(&directory);
    let (mut editor, target) = painted(1);
    let step = strokes(editor.document());
    paint(&mut editor, target, 2);
    let current = strokes(editor.document());
    save(&mut store, &editor);
    let [step, current] = [step, current].map(|tile| place(&store, &tile));
    drop((editor, store));
    damage(&step);
    let mut store = open(&directory);
    let agreed = offered(&mut store).0;
    assert_eq!(agreed, lost_steps(1, 0));
    damage(&current);
    drop(store);
    let mut store = open(&directory);
    let process = crate::MemoryBudget::process;
    let refused = agree(&mut store, &agreed, &NEVER, process()).err().unwrap();
    assert_eq!(refused.copy, Some(CopyOffer { blank: 1, ..lost_steps(1, 0) }));
    let cancelled = agree(&mut store, &refused.copy.unwrap(), &AtomicBool::new(true), process()).err().unwrap();
    assert_eq!(cancelled.copy, None);
}

#[test]
fn a_copy_that_would_lose_more_than_was_agreed_asks_again() {
    bounded(|| {
        let directory = Directory::new();
        let mut store = open(&directory);
        let mut live = selection_editor(256, limited(1024 * MIB), (0..=5).map(|step| one_page_mask(256, step)));
        for _ in 0..2 { assert!(live.undo().unwrap()); }
        save(&mut store, &live);
        drop(live);
        let offer = |undo, redo| CopyOffer { undo: Steps { kept: undo, total: 3 }, redo: Steps { kept: redo, total: 2 }, ..NEWEST };
        let lengths = |opened: OpenSession| [opened.editor.undo_len(), opened.editor.redo_len()];
        let agreed = store.load_with_budget(ProjectLimits::default(), &NEVER, tight(FIVE_PAGES)).wait().err().unwrap().copy.unwrap();
        assert_eq!(agreed, offer(3, 1));
        let refused = agree(&mut store, &agreed, &NEVER, tight(TWO_PAGES)).err().expect("steps the copy was to have are gone");
        assert_eq!(refused.copy, Some(offer(1, 0)));
        let fewer = refused.copy.unwrap();
        for (budget, kept) in [(tight(TWO_PAGES), [1, 0]), (tight(FIVE_PAGES), [3, 1]), (limited(1024 * MIB), [3, 2])] {
            assert_eq!(lengths(agree(&mut store, &fewer, &NEVER, budget).unwrap()), kept, "a copy with more than was agreed is taken");
        }
    });
    let directory = Directory::new();
    let mut store = open(&directory);
    let (editor, tiles) = grid(&[1, 2, 3]);
    save(&mut store, &editor);
    let [first, second, _] = tiles.map(|tile| place(&store, &tile));
    drop((editor, store));
    damage(&first);
    let agreed = offered(&mut open(&directory)).0;
    assert_eq!(agreed, LOST_TILE);
    damage(&second);
    let refused = agree(&mut open(&directory), &agreed, &NEVER, crate::MemoryBudget::process()).err().expect("a second blank tile was never agreed");
    assert_eq!(refused.copy, Some(CopyOffer { blank: 2, ..LOST_TILE }));
}

fn grid<const N: usize>(markers: &[u32; N]) -> (Editor, [Arc<TileBlob>; N]) {
    let mut document = Document::new(PortableId::random(), N as u32 * TILE_SIZE, TILE_SIZE, DocumentNames { paint: "ink".into(), paper: "paper".into() });
    let mut made = BTreeMap::new();
    let tiles = markers.map(|marker| made.entry(marker).or_insert_with(|| first_tile(&tile_revision(marker))).clone());
    let placed = (0..).zip(&tiles).map(|(column, tile)| (TileKey { plane: RasterPlane::Color, coordinate: [column, 0] }, RasterTile::backed_shared(tile.clone()))).collect();
    *document.target_raster_mut(document.working.target.unwrap()).unwrap() = RasterRevision::backed(RasterData { tiles: placed, ..Default::default() });
    (Editor::new(document), tiles)
}

#[test]
fn one_lost_tile_that_is_used_everywhere_needs_memory_for_one_blank() {
    bounded(|| {
        let directory = Directory::new();
        let mut store = open(&directory);
        let (editor, tiles) = grid(&std::array::from_fn::<u32, 64, _>(|column| if column == 0 { 1 } else { 2 }));
        save(&mut store, &editor);
        let shared = place(&store, &tiles[1]);
        drop((editor, store));
        damage(&shared);
        let mut store = open(&directory);
        let refused = store.load_with_budget(ProjectLimits::default(), &NEVER, tight(16 * 1024)).wait().err().unwrap();
        assert_eq!(refused.copy, Some(LOST_TILE), "{}", refused.cause);
        let copy = agree(&mut store, &LOST_TILE, &NEVER, tight(16 * 1024)).unwrap().editor;
        let raster = copy.document().artwork.paint.iter().next().unwrap().2.raster.wait_data().unwrap();
        let blanks = raster.tiles.values().filter(|tile| tile.wait_backing().unwrap().decode_on_worker().unwrap().iter().all(|byte| *byte == 0)).count();
        assert_eq!((raster.tiles.len(), blanks), (64, 63));
    });
}

fn released(directory: &Directory) { copy_fixture(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session"), &directory.0); }

#[cfg(unix)]
#[test]
fn a_full_disk_leaves_a_released_drawing_readable() {
    use std::os::unix::fs::PermissionsExt;
    let [directory, separate] = [(); 2].map(|()| Directory::new());
    for copy in [&directory, &separate] { released(copy); fs::write(copy.0.join(".lock"), b"").unwrap(); }
    let kept = files(&directory.0);
    let history = session_history(&separate.0);
    let room = |mode| for folder in ["", "resources", "generations"] { fs::set_permissions(directory.0.join(folder), fs::Permissions::from_mode(mode)).unwrap(); };
    room(0o555);
    let opened = SessionStore::open(&directory.0).wait().and_then(|mut store| Ok((store.load(ProjectLimits::default(), &NEVER).wait()?.unwrap(), store)));
    room(0o755);
    let (mut opened, mut store) = opened.unwrap();
    assert_eq!(files(&directory.0), kept);
    assert!(!directory.0.join("packs").exists());
    let capture = opened.editor.capture_session(opened.editor.capture(1, Default::default()).unwrap()).unwrap();
    store.checkpoint(&capture, opened.metadata.clone(), &NEVER).wait().unwrap();
    assert_eq!(restored_history(&mut opened), history, "the open drawing reads on while its files are packed");
    drop((opened, store));
    assert_eq!(session_history(&directory.0), history, "the first checkpoint packs every step");
    assert!(directory.0.join("packs").exists());
}

#[test]
fn a_released_drawing_that_lost_the_file_of_an_old_step_is_offered_without_its_steps() {
    let [directory, separate] = [(); 2].map(|()| Directory::new());
    for copy in [&directory, &separate] { released(copy); }
    lose_an_old_step(&directory);
    let (offer, copy) = offered(&mut open(&directory));
    assert_eq!(offer, lost_steps(2, 1));
    assert_eq!(picture(copy.editor.document()), picture(whole(&mut open(&separate)).document()));
}
#[test]
fn opening_a_store_that_lost_its_head_deletes_nothing() {
    let directory = Directory::new();
    released(&directory);
    lose_an_old_step(&directory);
    let offer = offered(&mut open(&directory)).0;
    let head = directory.0.join("head.json");
    let newest = fs::read(&head).unwrap();
    fs::remove_file(&head).unwrap();
    let kept = files(&directory.0);
    assert!(["generations", "resources"].iter().all(|folder| kept.keys().any(|path| path.starts_with(directory.0.join(folder)))));
    assert!(open(&directory).load(ProjectLimits::default(), &NEVER).wait().unwrap().is_none());
    assert_eq!(files(&directory.0), kept, "a restore deleted files");
    assert!(agree(&mut open(&directory), &offer, &NEVER, crate::MemoryBudget::process()).is_err());
    assert_eq!(files(&directory.0), kept, "Open a Copy deleted files");
    fs::write(&head, &newest).unwrap();
    assert_eq!(offered(&mut open(&directory)).0, offer);
    fs::remove_file(&head).unwrap();
    let mut store = open(&directory);
    let id = save(&mut store, &painted(1).0);
    let left = files(&directory.0).into_keys().filter(|path| kept.contains_key(path)).collect::<Vec<_>>();
    assert!(left.is_empty() && store.generation_path(id).exists(), "the first checkpoint cleans up: {left:?}");
}
fn lose_an_old_step(directory: &Directory) { fs::remove_file(directory.0.join("resources/2377800847024b478ffc50275dec460f.bin")).unwrap(); }
fn picture(document: &Document) -> Vec<BTreeMap<TileKey, Vec<u8>>> {
    let pixels = |tile: &RasterTile| tile.wait_backing().unwrap().decode_on_worker().unwrap();
    document.artwork.paint.iter().map(|(_, _, paint)| paint.raster.wait_data().unwrap().tiles.iter().map(|(key, tile)| (*key, pixels(tile))).collect()).collect()
}

#[test]
fn files_of_a_closed_released_drawing_stay_while_another_drawing_reads_them() {
    for discarded in [false, true] {
        let [original, separate] = [(); 2].map(|()| Directory::new());
        released(&original);
        if discarded { lose_an_old_step(&original); }
        let mut store = open(&original);
        let reader = if discarded { offered(&mut store).1.editor } else { Editor::new(Document::from_artwork(whole(&mut store).document().artwork.clone()).unwrap()) };
        save(&mut open(&separate), &reader);
        let shown = picture(reader.document());
        assert!(shown.iter().any(|tiles| !tiles.is_empty()));
        store.mark_unneeded().wait().unwrap();
        drop(store);
        let sweep = || {
            let Ok(SweepClaim::Claimed(store)) = claim_sweep_path(&original.0) else { panic!("the closed drawing is still open") };
            assert!(store.is_deletable().wait().unwrap());
            store.destroy().wait().unwrap();
        };
        sweep();
        for tile in reader.retained_tiles().blobs().unwrap() { tile.compressed.read_source().unwrap().evict(); }
        assert_eq!(picture(reader.document()), shown, "discarded after opening a copy: {discarded}");
        drop(reader);
        sweep();
        assert!(!original.0.join("resources").exists(), "nothing reads the files any more");
    }
}

fn one_file_per_tile(directory: &Directory, tiles: u32) {
    let packed = Directory::new();
    let mut store = open(&packed);
    let id = checkpoint(&mut store, &many_tiles(tiles), &NEVER).unwrap();
    let mut session = serde_json::from_slice::<serde_json::Value>(&fs::read(store.generation_path(id)).unwrap()).unwrap()["session"].take();
    for folder in ["resources", "generations"] { fs::create_dir_all(directory.0.join(folder)).unwrap(); }
    let mut end = 0;
    for resource in session["resources"].as_array_mut().unwrap() {
        let number = |value: &serde_json::Value| value.as_str().unwrap().parse::<usize>().unwrap();
        let (offset, length) = (number(&resource["location"]["offset"]), number(&resource["bytes"]));
        let pack = fs::read(store.path.join(resource["location"]["pack"].as_str().unwrap())).unwrap();
        fs::write(directory.0.join("resources").join(format!("{}.bin", resource["id"].as_str().unwrap())), &pack[offset..offset + length]).unwrap();
        resource["location"] = serde_json::json!({ "pack": "data/tiles-1.bin", "offset": end.to_string() });
        end += length;
    }
    let bytes = serde_json::to_vec(&session).unwrap();
    fs::write(directory.0.join("generations").join(format!("{id}.json")), &bytes).unwrap();
    fs::write(directory.0.join("head.json"), serde_json::to_vec(&serde_json::json!({ "current": Generation::new(id, &bytes), "previous": null })).unwrap()).unwrap();
}
#[cfg(unix)]
fn open_under_the_usual_file_limit(test: &str, sizes: &[u32]) {
    const CHILD: &str = "CAPY_TEST_USUAL_FILE_LIMIT";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("package::session_store::copy_tests::{test}"), "--test-threads=1"]).env(CHILD, "1").output().unwrap();
        let printed = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && printed.contains("1 passed; 0 failed"), "{printed}{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) }, 0);
    limit.rlim_cur = 1024;
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    let opened = sizes.iter().map(|tiles| {
        let directory = Directory::new();
        one_file_per_tile(&directory, *tiles);
        let mut store = open(&directory);
        let editor = store.load(ProjectLimits::default(), &NEVER).wait().unwrap_or_else(|refusal| panic!("{tiles} tiles: {}", refusal.cause)).unwrap().editor;
        (editor, store, directory)
    }).collect::<Vec<_>>();
    for ((editor, ..), count) in opened.iter().zip(sizes) {
        let raster = editor.document().artwork.paint.iter().next().unwrap().2.raster.wait_data().unwrap();
        assert_eq!(raster.tiles.len(), *count as usize);
        for (key, tile) in &raster.tiles {
            let pixels = tile.wait_backing().unwrap().decode_on_worker().unwrap();
            let index = key.coordinate[0] + 50 * key.coordinate[1];
            assert!(pixels[..4] == index.to_le_bytes() && pixels[4..].iter().all(|byte| *byte == 37), "tile {index} of {count}");
        }
    }
}
#[cfg(unix)]
#[test]
fn two_large_released_drawings_open_together() { open_under_the_usual_file_limit("two_large_released_drawings_open_together", &[600, 600]); }
#[cfg(unix)]
#[test]
fn a_released_drawing_with_more_tiles_than_open_files_opens() { open_under_the_usual_file_limit("a_released_drawing_with_more_tiles_than_open_files_opens", &[1100]); }

fn rewrite(store: &SessionStore, change: impl Fn(&mut serde_json::Value)) {
    let mut head = store.head.clone().unwrap();
    for generation in std::iter::once(&mut head.current).chain(head.previous.as_mut()) {
        let path = store.path.join("generations").join(format!("{}.json", generation.id));
        let mut stored = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut stored);
        let bytes = serde_json::to_vec(&stored).unwrap();
        fs::write(path, &bytes).unwrap();
        *generation = Generation::new(generation.id, &bytes);
    }
    head::publish(&*store._owner.io, store.sequence, &head).wait().unwrap();
}

#[test]
fn a_picture_that_fits_without_its_steps_is_offered_without_them() {
    for damaged in [false, true] {
        bounded(move || {
            let directory = Directory::new();
            let mut store = open(&directory);
            let mut document = Document::new(PortableId::random(), 2 * TILE_SIZE, TILE_SIZE, DocumentNames { paint: "ink".into(), paper: "paper".into() });
            let target = document.working.target.unwrap();
            let SourceTarget::Paint(layer) = target else { panic!("a paint layer") };
            let mut seed = 1_u64;
            let noise = || (0..4 * TILE_SIZE).map(|_| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed as u8 }).collect();
            document.artwork.paint.get_mut(layer).unwrap().base = Some(PaintBase::new(photo_of(SourceChannels::GrayAlpha, SampleDepth::U8, noise)));
            let mut editor = Editor::new(document);
            for marker in 1..=2 { paint(&mut editor, target, marker); save(&mut store, &editor); }
            let newest = place(&store, &strokes(editor.document()));
            rewrite(&store, |stored| for object in stored["session"]["objects"].as_array_mut().unwrap() {
                if object["record"]["type"] == "capy.paint-source/2" && object["index"].is_null() { object["record"]["data"]["color_mode"] = "grayscale".into(); }
            });
            drop((editor, store));
            if damaged { damage(&newest); }
            let mut store = open(&directory);
            let refused = store.load_with_budget(ProjectLimits::default(), &NEVER, tight(MIB / 8)).wait().err().unwrap();
            let total = if damaged { 1 } else { 2 };
            assert_eq!(refused.copy, Some(CopyOffer { older: damaged, damaged, undo: Steps { kept: 0, total }, ..NEWEST }), "{}", refused.cause);
            assert_eq!(tag(&agree(&mut store, &refused.copy.unwrap(), &NEVER, tight(MIB / 8)).unwrap().editor), total as u32);
            let refused = store.load_with_budget(ProjectLimits::default(), &NEVER, tight(0)).wait().err().unwrap();
            assert_eq!(refused, crate::MEMORY_BUDGET_EXCEEDED.into(), "without room for the picture nothing is offered");
        });
    }
}

fn photo(channels: SourceChannels, depth: SampleDepth) -> Image {
    let sample = match depth { SampleDepth::F32 => 0.25_f32.to_le_bytes().to_vec(), SampleDepth::F16 => 0x3400_u16.to_le_bytes().to_vec(), _ => vec![40; depth.bytes()] };
    photo_of(channels, depth, || sample.repeat(channels.count() * 2 * TILE_SIZE as usize))
}
fn photo_of(channels: SourceChannels, depth: SampleDepth, mut row: impl FnMut() -> Vec<u8>) -> Image {
    let profile = if depth.is_float() { ColorProfile::default() } else { ColorProfile::Icc(vec![9; 64].into()) };
    let interpretation = SourceInterpretation { channels, depth, profile, profile_assumed: false };
    let mut source = SourceBuilder::new([2 * TILE_SIZE, TILE_SIZE], interpretation, 1 << 26).unwrap();
    for _ in 0..TILE_SIZE { source.push_row(&row()).unwrap(); }
    Image::new(Arc::new(source.finish().unwrap()))
}

#[test]
fn tiles_that_cannot_be_read_stay_blank_through_checkpoints_and_saving() {
    type Lost = fn(&Document) -> Arc<TileBlob>;
    type Case = (&'static str, SourceChannels, SampleDepth, bool, Lost, Vec<u8>);
    let base: Lost = |document| document.artwork.paint.iter().next().unwrap().2.base.as_ref().unwrap().image.tiles[&[0, 0]].clone();
    let mask: Lost = |document| first_tile(&document.artwork.coverage.iter().next().unwrap().2.raster);
    let full = u8::MAX;
    let cases: [Case; 10] = [
        ("paint over a photo", SourceChannels::Rgb, SampleDepth::U8, false, strokes, vec![0; 4]),
        ("a mask", SourceChannels::Rgb, SampleDepth::U8, false, mask, vec![0]),
        ("an inverted mask", SourceChannels::Rgb, SampleDepth::U8, true, mask, vec![full]),
        ("a gray photo", SourceChannels::Gray, SampleDepth::U16, false, base, vec![0; 2]),
        ("a gray photo with alpha", SourceChannels::GrayAlpha, SampleDepth::U8, false, base, vec![0, full]),
        ("a color photo", SourceChannels::Rgb, SampleDepth::U8, false, base, vec![0; 3]),
        ("a deep photo with alpha", SourceChannels::Rgba, SampleDepth::U16, false, base, vec![0, 0, 0, 0, 0, 0, full, full]),
        ("an HDR photo", SourceChannels::Rgba, SampleDepth::F16, false, base, [0, 0, 0, 0x3c00_u16].map(u16::to_le_bytes).concat()),
        ("a wide HDR photo", SourceChannels::Rgba, SampleDepth::F32, false, base, [0., 0., 0., 1_f32].map(f32::to_le_bytes).concat()),
        ("a print photo", SourceChannels::Cmyk, SampleDepth::U8, false, base, vec![0, 0, 0, full]),
    ];
    for (name, channels, depth, inverted, lost, expected) in cases {
        for checkpoints in [1, 2] {
            let photo = photo(channels, depth);
            let mut document = Document::new(PortableId::random(), 2 * TILE_SIZE, TILE_SIZE, DocumentNames { paint: "ink".into(), paper: "paper".into() });
            let target = document.working.target.unwrap();
            let SourceTarget::Paint(paint) = target else { panic!("a paint layer") };
            *document.target_raster_mut(target).unwrap() = tile_revision(77);
            document.artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(photo.clone()));
            let key = TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] };
            let descriptor = key.plane.descriptor(document.composition().color);
            let covered = TileBlob::encode(descriptor, &vec![90; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap();
            let raster = RasterRevision::backed(RasterData { tiles: [(key, RasterTile::backed(covered))].into(), ..Default::default() });
            let coverage = CoverageSource { domain: [2 * TILE_SIZE, TILE_SIZE], raster, default_coverage: 1., operations: Arc::default() };
            let source = document.artwork.coverage.insert(PortableId::random(), coverage).unwrap();
            let layer = document.working.occurrence.unwrap();
            document.artwork.occurrences.get_mut(layer).unwrap().mask = Some(MaskUse { source, enabled: true, linked: true, inverted, offset: [0; 2] });
            let editor = Editor::new(Document::from_artwork(document.artwork).unwrap());
            let directory = Directory::new();
            let mut store = open(&directory);
            for _ in 0..checkpoints { save(&mut store, &editor); }
            let lost_tile = place(&store, &lost(editor.document()));
            drop((editor, store));
            damage(&lost_tile);
            let (offer, copy) = offered(&mut open(&directory));
            assert_eq!(offer, LOST_TILE, "{name}");
            let check = |document: &Document, when: &str| {
                let pixels = lost(document).decode_on_worker().unwrap();
                assert!(pixels.chunks(expected.len()).all(|pixel| *pixel == expected[..]), "{name} {when}: {:?}", &pixels[..expected.len()]);
                let kept = &document.artwork.paint.iter().next().unwrap().2.base.as_ref().unwrap().image.tiles[&[1, 0]];
                assert_eq!(*kept.decode_on_worker().unwrap(), *photo.tiles[&[1, 0]].decode_on_worker().unwrap(), "{name} {when}");
            };
            check(copy.editor.document(), "in the copy");
            let separate = Directory::new();
            save(&mut open(&separate), &copy.editor);
            check(whole(&mut open(&separate)).document(), "after a restart");
            let capture = copy.editor.capture(1, Default::default()).unwrap();
            let mut saved = Vec::new();
            PreparedPackage::prepare(&capture, None, &NEVER).unwrap().write(&mut saved, &NEVER).unwrap();
            let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
            let OpenOutcome::Candidate { artwork, .. } = codec::open(backing, ProjectLimits::default(), &NEVER).unwrap() else { panic!("{name}: the saved copy opens") };
            check(&Document::from_artwork(artwork).unwrap(), "after saving");
        }
    }
}
