use std::path::PathBuf;

use font_library::{Packed, UnpackError, library};
use read_fonts::tables::glyf::{Anchor, CompositeGlyphFlags, Glyph};
use read_fonts::types::{GlyphId, Tag};
use read_fonts::{FontRef, TableProvider};
use sha2::{Digest, Sha256};

const HEAD: Tag = Tag::new(b"head");
const HMTX: Tag = Tag::new(b"hmtx");

fn packed_file(packed: &Packed) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library").join(&packed.file);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn number(whole: &mut Sha256, value: i16) {
    whole.update(value.to_be_bytes());
}

fn add_outline(whole: &mut Sha256, glyph: Option<Glyph>) {
    let Some(glyph) = glyph.filter(|glyph| glyph.number_of_contours() != 0) else {
        return whole.update([0]);
    };
    whole.update([if matches!(glyph, Glyph::Simple(_)) { 1 } else { 2 }]);
    for edge in [glyph.x_min(), glyph.y_min(), glyph.x_max(), glyph.y_max()] {
        number(whole, edge);
    }
    match glyph {
        Glyph::Simple(glyph) => {
            number(whole, glyph.number_of_contours());
            for end in glyph.end_pts_of_contours() {
                whole.update(end.get().to_be_bytes());
            }
            for point in glyph.points() {
                number(whole, point.x);
                number(whole, point.y);
                whole.update([u8::from(point.on_curve)]);
            }
            whole.update(glyph.instructions());
        }
        Glyph::Composite(glyph) => {
            let kept = CompositeGlyphFlags::ROUND_XY_TO_GRID
                | CompositeGlyphFlags::USE_MY_METRICS
                | CompositeGlyphFlags::OVERLAP_COMPOUND
                | CompositeGlyphFlags::SCALED_COMPONENT_OFFSET
                | CompositeGlyphFlags::UNSCALED_COMPONENT_OFFSET;
            for part in glyph.components() {
                whole.update((part.flags & kept).bits().to_be_bytes());
                whole.update((part.glyph.to_u32() as u16).to_be_bytes());
                let (x, y) = match part.anchor {
                    Anchor::Offset { x, y } => (i32::from(x), i32::from(y)),
                    Anchor::Point { base, component } => (i32::from(base), i32::from(component)),
                };
                whole.update(x.to_be_bytes());
                whole.update(y.to_be_bytes());
                let matrix = part.transform;
                for value in [matrix.xx, matrix.yx, matrix.xy, matrix.yy] {
                    number(whole, value.to_bits());
                }
            }
            whole.update(glyph.instructions().unwrap_or_default());
        }
    }
}

fn contents(data: &[u8]) -> String {
    let font = FontRef::new(data).unwrap();
    let mut whole = Sha256::new();
    let mut tags: Vec<_> = font.table_directory().table_records().iter().map(|record| record.tag()).collect();
    tags.sort();
    for tag in tags.into_iter().filter(|tag| ![b"DSIG", b"glyf", b"loca"].contains(&&tag.to_be_bytes())) {
        let mut raw = font.table_data(tag).unwrap().as_bytes().to_vec();
        if tag == HEAD {
            raw[8..12].fill(0);
            raw[50..52].fill(0);
            raw[16] &= !0x08;
        }
        if tag == HMTX {
            let hmtx = font.hmtx().unwrap();
            let glyphs = (0..font.maxp().unwrap().num_glyphs()).map(GlyphId::from);
            raw = glyphs.flat_map(|glyph| [hmtx.advance(glyph).unwrap().to_be_bytes(), hmtx.side_bearing(glyph).unwrap().to_be_bytes()]).flatten().collect();
        }
        whole.update(tag.to_be_bytes());
        whole.update((raw.len() as u32).to_be_bytes());
        whole.update(raw);
    }
    if let (Ok(loca), Ok(glyf)) = (font.loca(None), font.glyf()) {
        for glyph in 0..font.maxp().unwrap().num_glyphs() {
            add_outline(&mut whole, loca.get_glyf(GlyphId::from(glyph), &glyf).unwrap());
        }
    }
    whole.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn every_file_unpacks_to_what_was_packed() {
    let expected: Vec<_> = include_str!("contents.tsv").lines().map(|line| line.split_once('\t').unwrap()).collect();
    let packed: Vec<_> = library().fonts.iter().flat_map(|font| &font.faces).filter_map(|face| face.packed.as_ref()).collect();
    assert_eq!(packed.len(), expected.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while let Some(packed) = packed.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let file = packed_file(packed);
                    assert_eq!(file.len(), packed.bytes, "{}", packed.file);
                    let (_, inside) = expected.iter().find(|(name, _)| *name == packed.file).unwrap();
                    assert_eq!(&contents(&library().unpack(&file).unwrap()), inside, "{}", packed.file);
                }
            });
        }
    });
}

#[test]
fn a_file_with_one_wrong_byte_is_refused() {
    let packed = library().font("griffy").unwrap().faces[0].packed.as_ref().unwrap();
    let mut file = packed_file(packed);
    file[4000] ^= 1;
    assert_eq!(library().unpack(&file), Err(UnpackError::UnknownFile));
}
