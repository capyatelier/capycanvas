use psd_format::compression::{PlaneLayout, decode_planes, encode_planes, packbits};
use psd_format::filter_effects::{EffectsPlane, FilterEffects, FilterEffectsItem};
use psd_format::layer::Rect;
use psd_format::metadata::{MetadataItem, parse_shmd, write_shmd};
use psd_format::testgen;
use psd_format::*;

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *state
}

fn pick_version(rng: &mut u64) -> Version {
    if next_u64(rng) & 1 == 0 { Version::Psd } else { Version::Psb }
}

fn pick_compression(rng: &mut u64) -> Compression {
    Compression::ALL[(next_u64(rng) as usize) % Compression::ALL.len()]
}

fn pick_depth(rng: &mut u64) -> u16 {
    [1u16, 8, 16, 32][(next_u64(rng) as usize) % 4]
}

#[test]
fn packbits_roundtrip() {
    let mut rng = 0x9100_0001u64;
    for _ in 0..128 {
        let len = (next_u64(&mut rng) % 600) as usize;
        let data: Vec<u8> = (0..len).map(|_| (next_u64(&mut rng) >> 56) as u8).collect();
        let enc = packbits::encode_vec(&data);
        assert_eq!(packbits::decode(&enc, data.len()).unwrap(), data);
        assert!(enc.len() <= data.len() + data.len().div_ceil(128));
    }
}

#[test]
fn packbits_runs_roundtrip() {
    let mut rng = 0x9100_0002u64;
    for _ in 0..128 {
        let run_count = (next_u64(&mut rng) % 20) as usize;
        let mut data = Vec::new();
        for _ in 0..run_count {
            let b = (next_u64(&mut rng) >> 56) as u8;
            let n = 1 + (next_u64(&mut rng) % 299) as usize;
            data.extend(std::iter::repeat_n(b, n));
        }
        let enc = packbits::encode_vec(&data);
        assert_eq!(packbits::decode(&enc, data.len()).unwrap(), data);
    }
}

#[test]
fn packbits_decode_garbage_never_panics() {
    let mut rng = 0x9100_0003u64;
    for _ in 0..128 {
        let len = (next_u64(&mut rng) % 64) as usize;
        let data: Vec<u8> = (0..len).map(|_| (next_u64(&mut rng) >> 56) as u8).collect();
        let n = (next_u64(&mut rng) % 512) as usize;
        let _ = packbits::decode(&data, n);
    }
}

#[test]
fn channel_codecs_roundtrip() {
    let mut rng = 0x9100_0004u64;
    for _ in 0..128 {
        let w = (next_u64(&mut rng) % 40) as usize;
        let h = (next_u64(&mut rng) % 12) as usize;
        let planes = 1 + (next_u64(&mut rng) % 3) as usize;
        let d = pick_depth(&mut rng);
        let v = pick_version(&mut rng);
        let c = pick_compression(&mut rng);
        let l = PlaneLayout { planes, width: w, height: h, depth: d, version: v };
        let n = l.decoded_len().unwrap();
        let data: Vec<u8> = (0..n).map(|_| {
            let x = next_u64(&mut rng);
            if x >> 62 == 0 { 0 } else { (x >> 33) as u8 }
        }).collect();
        let enc = encode_planes(c, &data, &l).unwrap();
        assert_eq!(decode_planes(c, &enc, &l).unwrap(), data);
    }
}

#[test]
fn channel_decode_garbage_never_panics() {
    let mut rng = 0x9100_0005u64;
    for _ in 0..128 {
        let len = (next_u64(&mut rng) % 128) as usize;
        let data: Vec<u8> = (0..len).map(|_| (next_u64(&mut rng) >> 56) as u8).collect();
        let l = PlaneLayout {
            planes: 1,
            width: (next_u64(&mut rng) % 20) as usize,
            height: (next_u64(&mut rng) % 8) as usize,
            depth: pick_depth(&mut rng),
            version: pick_version(&mut rng),
        };
        let c = (next_u64(&mut rng) % 5) as u16;
        let _ = decode_planes(Compression::from_u16(c), &data, &l);
    }
}

#[test]
fn generated_small_files_roundtrip() {
    for v in [Version::Psd, Version::Psb] {
        for c in Compression::ALL {
            let f = testgen::small(v, c);
            let b = f.to_bytes().unwrap();
            let p = PsdFile::from_bytes(&b).unwrap();
            assert_eq!(&p, &f);
            assert_eq!(p.to_bytes().unwrap(), b);
        }
    }
}

#[test]
fn merged_only_random_sizes_roundtrip() {
    let mut rng = 0x9100_0006u64;
    for _ in 0..128 {
        let w = 1 + (next_u64(&mut rng) % 29) as u32;
        let h = 1 + (next_u64(&mut rng) % 9) as u32;
        let v = pick_version(&mut rng);
        let c = pick_compression(&mut rng);
        let mode = testgen::MODES[(next_u64(&mut rng) as usize) % testgen::MODES.len()];
        let depths = testgen::mode_depths(mode);
        let d = depths[(next_u64(&mut rng) as usize) % depths.len()];
        let f = testgen::merged_only(v, mode, d, c, w, h);
        let b = f.to_bytes().unwrap();
        let p = PsdFile::from_bytes(&b).unwrap();
        assert_eq!(&p, &f);
        assert_eq!(p.to_bytes().unwrap(), b);
    }
}

#[test]
fn builder_random_layers_roundtrip() {
    let mut rng = 0x9100_0007u64;
    let names = ["", "Red", "äöü", "レイヤー", "Emoji 😀", "Layer 123"];
    for _ in 0..64 {
        let v = pick_version(&mut rng);
        let c = pick_compression(&mut rng);
        let sixteen = next_u64(&mut rng) & 1 == 1;
        let depth = if sixteen { 16 } else { 8 };
        let count = (next_u64(&mut rng) % 6) as usize;
        let mut b = PsdBuilder::new(16, 16).version(v).compression(c).depth(depth);
        let mut expected = Vec::new();
        for i in 0..count {
            let x = (next_u64(&mut rng) % 40) as i32 - 20;
            let y = (next_u64(&mut rng) % 40) as i32 - 20;
            let w = (next_u64(&mut rng) % 9) as u32;
            let h = (next_u64(&mut rng) % 9) as u32;
            let op = (next_u64(&mut rng) >> 56) as u8;
            let bm = BlendMode::ALL[(next_u64(&mut rng) as usize) % BlendMode::ALL.len()];
            let vis = next_u64(&mut rng) & 1 == 1;
            let name = names[(next_u64(&mut rng) as usize) % names.len()].to_owned();
            let n = (w * h) as usize;
            let px8: Vec<u8> = (0..n * 4).map(|k| (k * 31 + i * 7) as u8).collect();
            let pixels = if sixteen {
                PixelData::Rgba16(px8.iter().map(|&p| u16::from(p) * 257).collect())
            } else {
                PixelData::Rgba8(px8.clone())
            };
            let mut s = LayerSpec::new(name.clone(), x, y, w, h, pixels);
            s.opacity = op;
            s.blend_mode = bm;
            s.visible = vis;
            b.push_layer(s);
            expected.push((name, px8, op, bm, vis));
        }
        let bytes = b.to_bytes().unwrap();
        let f = PsdFile::from_bytes(&bytes).unwrap();
        assert_eq!(f.to_bytes().unwrap(), bytes);
        assert_eq!(f.layers().len(), expected.len());
        for (l, (name, px, op, bm, vis)) in f.iter_layers().zip(expected) {
            assert_eq!(l.name(), name);
            assert_eq!(l.rgba8().unwrap().data, px);
            assert_eq!(l.record.opacity, op);
            assert_eq!(l.record.blend_mode, bm);
            assert_eq!(l.record.is_visible(), vis);
        }
    }
}

#[test]
fn tagged_blocks_and_metadata_and_filter_effects_roundtrip() {
    let mut rng = 0x9100_0008u64;
    for _ in 0..64 {
        let v = pick_version(&mut rng);
        let mut f = testgen::small(v, Compression::Raw);
        let count = (next_u64(&mut rng) % 8) as usize;
        for _ in 0..count {
            let key = (next_u64(&mut rng) as u32).to_be_bytes();
            let len = (next_u64(&mut rng) % 40) as usize;
            let data: Vec<u8> = (0..len).map(|_| (next_u64(&mut rng) >> 56) as u8).collect();
            let mut tb = TaggedBlock::new(key, data);
            if next_u64(&mut rng) & 1 == 1 { tb.signature = *b"8B64"; }
            f.global_blocks.push(tb);
        }
        let b = f.to_bytes().unwrap();
        let p = PsdFile::from_bytes(&b).unwrap();
        assert_eq!(&p, &f);
        assert_eq!(p.to_bytes().unwrap(), b);
    }

    let items = vec![MetadataItem::new(*b"cust", vec![1, 2, 3])];
    let bytes = write_shmd(&items);
    assert_eq!(parse_shmd(&bytes).unwrap(), items);

    let plane = EffectsPlane::encode(Compression::Rle, &[1, 2, 3, 4, 5, 6], 3, 2, 8).unwrap();
    let fx = FilterEffects {
        version: 1,
        items: vec![FilterEffectsItem {
            id: "a".into(),
            version: 1,
            rect: Rect { top: 0, left: 0, bottom: 2, right: 3 },
            depth: 8,
            max_channels: 3,
            slots: vec![Some(plane), None, None, None, None],
            mask: None,
        }],
    };
    let encoded = fx.to_bytes();
    assert_eq!(FilterEffects::parse(&encoded).unwrap(), fx);
}
