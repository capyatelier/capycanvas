use crate::plist::{Value, writer::ArchiveBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestCodec {
    Lzo,
    Lz4,
}

pub struct TestTile {
    pub col: u32,
    pub row: u32,
    pub stored: Vec<u8>,
}

pub struct TestLayer {
    pub uuid: String,
    pub name: String,
    pub tiles: Vec<TestTile>,
    pub fields: Vec<(&'static str, Value)>,
    pub mask: Option<(String, Vec<TestTile>, bool)>,
    pub text: Option<String>,
}

pub enum TestItem {
    Layer(TestLayer),
    Group { name: String, fields: Vec<(&'static str, Value)>, children: Vec<TestItem> },
    Unresolved,
    Foreign(Vec<TestItem>),
    MaskOf(usize),
}

pub struct TestDocument {
    pub size: (u32, u32),
    pub tile: u32,
    pub codec: TestCodec,
    pub fields: Vec<(&'static str, Value)>,
    pub objects: Vec<(&'static str, Vec<(&'static str, Value)>)>,
    pub items: Vec<TestItem>,
    pub thumbnail: Option<Vec<u8>>,
    pub composite: Option<Vec<TestTile>>,
    pub primary: Option<Primary>,
    pub reference_image: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug)]
pub enum Primary {
    Item(usize),
    MaskOf(usize),
}

pub const COMPOSITE_UUID: &str = "C0000000-0000-0000-0000-000000000001";

pub fn layer(uuid: &str, name: &str, tiles: Vec<TestTile>) -> TestLayer {
    TestLayer { uuid: uuid.into(), name: name.into(), tiles, fields: Vec::new(), mask: None, text: None }
}

pub fn solid_tile(col: u32, row: u32, (w, h): (u32, u32), premultiplied: [u8; 4]) -> TestTile {
    TestTile { col, row, stored: premultiplied.repeat((w * h) as usize) }
}

pub fn lzo_literals(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    match data.len() {
        0 => {}
        n @ 1..=238 => out.push(17 + n as u8),
        n => {
            out.push(0);
            let mut rest = n - 18;
            while rest > 255 {
                out.push(0);
                rest -= 255;
            }
            out.push(rest as u8);
        }
    }
    out.extend_from_slice(data);
    out.extend_from_slice(&[0x11, 0, 0]);
    out
}

pub fn apple_lz4(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let end = (at + (64 << 10)).min(data.len());
        let packed = lz4_flex::block::compress_with_dict(&data[at..end], &data[..at]);
        out.extend_from_slice(b"bv41");
        out.extend_from_slice(&((end - at) as u32).to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
        at = end;
    }
    out.extend_from_slice(b"bv4$");
    out
}

pub fn stored_zip(members: &[(String, Vec<u8>)]) -> Vec<u8> {
    let crc = layer_core::package::archive::crc32;
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data) in members {
        let offset = out.len() as u32;
        let header = |sig: u32, central: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if central { h.extend_from_slice(&20u16.to_le_bytes()); }
            h.extend_from_slice(&20u16.to_le_bytes());
            h.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
            h.extend_from_slice(&crc(data).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            if central {
                h.extend_from_slice(&[0; 10]);
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend_from_slice(&header(0x0403_4b50, false));
        out.extend_from_slice(data);
        directory.extend_from_slice(&header(0x0201_4b50, true));
    }
    let (cd_offset, cd_len) = (out.len() as u32, directory.len() as u32);
    out.extend_from_slice(&directory);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(members.len() as u16).to_le_bytes());
    out.extend_from_slice(&(members.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn tile_members(uuid: &str, tiles: &[TestTile], codec: TestCodec, members: &mut Vec<(String, Vec<u8>)>) {
    for tile in tiles {
        let (ext, packed) = match codec {
            TestCodec::Lzo => ("chunk", lzo_literals(&tile.stored)),
            TestCodec::Lz4 => ("lz4", apple_lz4(&tile.stored)),
        };
        members.push((format!("{uuid}/{}~{}.{ext}", tile.col, tile.row), packed));
    }
}

fn present(mut fields: Vec<(&str, Value)>) -> Vec<(&str, Value)> {
    let omitted: Vec<&str> = fields.iter().filter(|(_, value)| *value == Value::Null).map(|(key, _)| *key).collect();
    fields.retain(|(key, _)| !omitted.contains(key));
    fields
}

fn archive_item(b: &mut ArchiveBuilder, item: &TestItem, codec: TestCodec, members: &mut Vec<(String, Vec<u8>)>, leaves: &mut Vec<Value>) -> Value {
    let archived = match item {
        TestItem::Layer(l) => {
            tile_members(&l.uuid, &l.tiles, codec, members);
            let mut fields = vec![("UUID", b.string(&l.uuid)), ("name", b.string(&l.name))];
            if let Some((uuid, tiles, hidden)) = &l.mask {
                tile_members(uuid, tiles, codec, members);
                let mask_fields = vec![("UUID", b.string(uuid)), ("hidden", Value::Bool(*hidden))];
                fields.push(("mask", b.object(&["SilicaLayer", "NSObject"], mask_fields)));
            }
            if let Some(text) = &l.text {
                let words = b.string(text);
                let attributed = b.object(&["NSAttributedString", "NSObject"], vec![("NSString", words)]);
                fields.push(("text", b.object(&["ValkyrieText", "NSObject"], vec![("attributedString", attributed)])));
            }
            fields.extend(l.fields.iter().cloned());
            b.object(&["SilicaLayer", "NSObject"], present(fields))
        }
        TestItem::Group { name, fields, children } => {
            let kids: Vec<Value> = children.iter().map(|c| archive_item(b, c, codec, members, leaves)).collect();
            let children = b.array(kids);
            let mut all = vec![("name", b.string(name)), ("children", children)];
            all.extend(fields.iter().cloned());
            return b.object(&["SilicaGroup", "NSObject"], present(all));
        }
        TestItem::Unresolved => Value::Uid(u64::from(u32::MAX)),
        TestItem::MaskOf(at) => return b.field(&leaves[*at], "mask").expect("the layer has a mask"),
        TestItem::Foreign(children) => {
            let kids: Vec<Value> = children.iter().map(|c| archive_item(b, c, codec, members, leaves)).collect();
            return b.array(kids);
        }
    };
    leaves.push(archived.clone());
    archived
}

pub fn procreate_file(doc: &TestDocument) -> Vec<u8> {
    let mut b = ArchiveBuilder::new();
    let mut members = Vec::new();
    let mut leaves = Vec::new();
    let items: Vec<Value> = doc.items.iter().map(|item| archive_item(&mut b, item, doc.codec, &mut members, &mut leaves)).collect();
    let primary = doc.primary.map(|primary| match primary {
        Primary::Item(at) => leaves[at].clone(),
        Primary::MaskOf(at) => b.field(&leaves[at], "mask").expect("the selected layer has a mask"),
    });
    let (tree, flat) = (b.array(items), b.array(leaves));
    let size = b.string(&format!("{{{}, {}}}", doc.size.0, doc.size.1));
    let mut fields = vec![("size", size), ("tileSize", Value::Int(i64::from(doc.tile))), ("unwrappedLayers", tree), ("layers", flat)];
    fields.extend(doc.fields.iter().cloned());
    fields.extend(primary.map(|item| ("primaryItem", item)));
    fields = present(fields);
    for (key, object) in &doc.objects {
        fields.push((key, b.object(&["NSObject"], object.clone())));
    }
    if let Some(tiles) = &doc.composite {
        tile_members(COMPOSITE_UUID, tiles, doc.codec, &mut members);
        let composite = vec![("UUID", b.string(COMPOSITE_UUID)), ("type", Value::Int(1))];
        fields.push(("composite", b.object(&["SilicaLayer", "NSObject"], composite)));
    }
    let root = b.object(&["SilicaDocument", "NSObject"], fields);
    members.push(("Document.archive".into(), b.finish_version(root, 100_000)));
    if let Some(png) = &doc.thumbnail {
        members.push(("QuickLook/Thumbnail.png".into(), png.clone()));
    }
    if let Some(png) = &doc.reference_image {
        members.push(("ReferenceImage/ReferenceImage.png".into(), png.clone()));
    }
    stored_zip(&members)
}

pub fn test_procreate_sample() -> Vec<u8> {
    let mut ink = layer("A0000000-0000-0000-0000-000000000001", "Unknown Blend", vec![solid_tile(0, 0, (16, 16), [128, 0, 0, 128])]);
    ink.fields = vec![("extendedBlend2", Value::Int(99))];
    let mut title = layer("A0000000-0000-0000-0000-000000000002", "Title", vec![solid_tile(0, 0, (16, 16), [0, 0, 0, 255])]);
    title.text = Some("Title".into());
    procreate_file(&TestDocument {
        size: (16, 16),
        tile: 16,
        codec: TestCodec::Lzo,
        fields: Vec::new(),
        objects: Vec::new(),
        items: vec![TestItem::Layer(ink), TestItem::Layer(title)],
        thumbnail: Some(crate::clip::test_support::solid_png(16, 16, [30, 140, 220, 255])),
        composite: None,
        primary: None,
        reference_image: None,
    })
}
