use super::{
    container::{CLIP_MAGIC, parse_exta_blocks, parse_exta_blocks_with, scan_source},
    map::{build_psd_from_clip, preview_rgba_to_planes_with},
    sniff_clip,
    test_support::{make_block_stream, make_offscreen_attr, put_utf16be},
    tiles::{ClipAdmission, Packing, decode_clip_bitmap, decode_clip_tiles, packing, parse_offscreen_attribute},
};
use crate::{
    PsdImportError, PsdImportLimits, ReportGroup, ReportKind, SubstitutedBlend,
    import::import_psd_non_seekable_in,
    import_psd_bytes, import_psd_flattened_image, import_psd_flattened_image_from_reader,
    sqlite::{SqliteLimits, SqliteReadError, Value as SqlValue, has_csp_schema, open, test_database},
    tests::sample_paint_rgba,
};
use layer_core::{
    EffectValue, LayerBlend,
    authored::{Attachment, OccurrenceContent, vector::{Cap, snap}},
    package::storage_budget::{RESERVE_HEADROOM, StorageBudget, StorageFacts},
    raster::{RasterPlane, TILE_SIZE, TileKey},
};
use psd_format::{ReadAt, Source, Version, compression::zip_compress};
use std::{
    collections::HashMap,
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn sample_mask_u8(doc: &layer_core::Document, occ: &layer_core::Occurrence, doc_x: i64, doc_y: i64) -> u8 {
    let mask_use = occ.mask.as_ref().expect("occurrence has mask");
    let cov = doc.artwork.coverage.get(mask_use.source).unwrap();
    let origin = if mask_use.linked {
        [occ.offset[0] + mask_use.offset[0], occ.offset[1] + mask_use.offset[1]]
    } else {
        mask_use.offset
    };
    let lx = doc_x - origin[0];
    let ly = doc_y - origin[1];
    let default_q = (cov.default_coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
    if lx < 0 || ly < 0 || lx >= i64::from(cov.domain[0]) || ly >= i64::from(cov.domain[1]) {
        return default_q;
    }
    let tx = (lx as u32) / TILE_SIZE;
    let ty = (ly as u32) / TILE_SIZE;
    let rx = (lx as usize) % (TILE_SIZE as usize);
    let ry = (ly as usize) % (TILE_SIZE as usize);
    let key = TileKey { plane: RasterPlane::Mask, coordinate: [tx, ty] };
    let Some(data) = cov.raster.try_data().map(|r| r.unwrap()) else { return default_q };
    let Some(tile) = data.tiles.get(&key) else { return default_q };
    let raw = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    raw[ry * (TILE_SIZE as usize) + rx]
}


fn make_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(b"CHNK");
    out.extend_from_slice(tag);
    out.extend_from_slice(&(body.len() as u64).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn make_exta_chunk(name: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + name.len() + payload.len());
    body.extend_from_slice(&(name.len() as u64).to_be_bytes());
    body.extend_from_slice(name);
    body.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    body.extend_from_slice(payload);
    make_chunk(b"Exta", &body)
}

fn make_clip_file(sqli: &[u8], extas: &[(&[u8], Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(CLIP_MAGIC);
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&make_chunk(b"Head", &[0u8; 8]));
    for (name, data) in extas {
        out.extend_from_slice(&make_exta_chunk(name, data));
    }
    out.extend_from_slice(&make_chunk(b"SQLi", sqli));
    out.extend_from_slice(&make_chunk(b"Foot", &[]));
    out
}



fn compress_rgba_tile_fn(mut f: impl FnMut(usize, usize) -> [u8; 4]) -> Vec<u8> {
    const N: usize = 256 * 256;
    let mut raw = vec![0u8; 5 * N];
    for y in 0..256 {
        for x in 0..256 {
            let i = y * 256 + x;
            let rgba = f(x, y);
            raw[i] = rgba[3];
            let b = N + i * 4;
            raw[b] = rgba[2];
            raw[b + 1] = rgba[1];
            raw[b + 2] = rgba[0];
            raw[b + 3] = 255;
        }
    }
    zip_compress(&raw)
}

fn compress_rgba_tile(rgba: [u8; 4]) -> Vec<u8> {
    compress_rgba_tile_fn(|_, _| rgba)
}

fn compress_mask_tile(val: u8) -> Vec<u8> {
    zip_compress(&vec![val; 256 * 256])
}

fn png_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in tag.iter().chain(data.iter()) {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let blocks = raw.len().div_ceil(65_535).max(1);
    let mut out = Vec::with_capacity(2 + raw.len() + blocks * 5 + 4);
    out.extend_from_slice(&[0x78, 0x01]);
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in raw {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    let mut offset = 0usize;
    while offset < raw.len() || offset == 0 {
        let take = (raw.len() - offset).min(65_535);
        let is_last = offset + take >= raw.len();
        out.push(u8::from(is_last));
        let len = take as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&raw[offset..offset + take]);
        offset += take;
        if is_last { break; }
    }
    out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    out
}

fn make_png_rgba_uncompressed(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut scanline = Vec::with_capacity(1 + (w as usize) * 4);
    scanline.push(0);
    for _ in 0..w {
        scanline.extend_from_slice(&rgba);
    }
    let mut raw = Vec::with_capacity((h as usize) * scanline.len());
    for _ in 0..h {
        raw.extend_from_slice(&scanline);
    }
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &zlib_stored(&raw)));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn make_png_rgba(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut scanline = Vec::with_capacity(1 + (w as usize) * 4);
    scanline.push(0);
    for _ in 0..w {
        scanline.extend_from_slice(&rgba);
    }
    let mut raw = Vec::with_capacity((h as usize) * scanline.len());
    for _ in 0..h {
        raw.extend_from_slice(&scanline);
    }
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &zip_compress(&raw)));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

struct TestLayer {
    id: i64,
    name: &'static str,
    folder: i64,
    first_child: i64,
    next: i64,
    composite: i64,
    opacity: i64,
    clip: i64,
    visibility: i64,
    lock: i64,
    select: i64,
    output_attribute: i64,
    offset_x: i64,
    offset_y: i64,
    render_mipmap: i64,
    mask_mipmap: i64,
    use_palette: i64,
    palette_rgb: [i64; 3],
    draw_color_enable: i64,
    draw_color_rgb: [i64; 3],
    draw_color_sub_rgb: [i64; 3],
    paper_fill: bool,
    filter_info: Option<Vec<u8>>,
    gradation_info: Option<Vec<u8>>,
    effect_info: Option<Vec<u8>>,
    has_text: bool,
    frame_mipmap: i64,
    has_3d: bool,
    pose_3d: bool,
    color_reduction: Option<[i64; 3]>,
    animation_uuid: Option<&'static str>,
    timeline_mipmap: i64,
    timeline_offset_x: i64,
    resizable_mipmap: i64,
    resizable_info: Option<Vec<u8>>,
}

impl TestLayer {
    fn base(id: i64, name: &'static str) -> Self {
        Self {
            id,
            name,
            folder: 0,
            first_child: 0,
            next: 0,
            composite: 0,
            opacity: 256,
            clip: 0,
            visibility: 1,
            lock: 0,
            select: 256,
            output_attribute: 0,
            offset_x: 0,
            offset_y: 0,
            render_mipmap: 0,
            mask_mipmap: 0,
            use_palette: 0,
            palette_rgb: [0, 0, 0],
            draw_color_enable: 0,
            draw_color_rgb: [0, 0, 0],
            draw_color_sub_rgb: [0, 0, 0],
            paper_fill: false,
            filter_info: None,
            gradation_info: None,
            effect_info: None,
            has_text: false,
            frame_mipmap: 0,
            has_3d: false,
            pose_3d: false,
            color_reduction: None,
            animation_uuid: None,
            timeline_mipmap: 0,
            timeline_offset_x: 0,
            resizable_mipmap: 0,
            resizable_info: None,
        }
    }

    fn row(&self) -> Vec<SqlValue> {
        vec![
            SqlValue::Int(self.id),
            SqlValue::Text(self.name.into()),
            SqlValue::Int(self.folder),
            SqlValue::Int(self.first_child),
            SqlValue::Int(self.next),
            SqlValue::Int(self.composite),
            SqlValue::Int(self.opacity),
            SqlValue::Int(self.clip),
            SqlValue::Int(self.visibility),
            SqlValue::Int(self.lock),
            SqlValue::Int(self.select),
            SqlValue::Int(self.output_attribute),
            SqlValue::Int(self.offset_x),
            SqlValue::Int(self.offset_y),
            SqlValue::Int(self.render_mipmap),
            SqlValue::Int(self.mask_mipmap),
            SqlValue::Int(self.use_palette),
            SqlValue::Int(self.palette_rgb[0]),
            SqlValue::Int(self.palette_rgb[1]),
            SqlValue::Int(self.palette_rgb[2]),
            SqlValue::Int(self.draw_color_enable),
            SqlValue::Int(self.draw_color_rgb[0]),
            SqlValue::Int(self.draw_color_rgb[1]),
            SqlValue::Int(self.draw_color_rgb[2]),
            SqlValue::Int(self.draw_color_sub_rgb[0]),
            SqlValue::Int(self.draw_color_sub_rgb[1]),
            SqlValue::Int(self.draw_color_sub_rgb[2]),
            if self.paper_fill { SqlValue::Blob(vec![0; 4]) } else { SqlValue::Null },
            self.filter_info.clone().map_or(SqlValue::Null, SqlValue::Blob),
            self.gradation_info.clone().map_or(SqlValue::Null, SqlValue::Blob),
            self.effect_info.clone().map_or(SqlValue::Null, SqlValue::Blob),
            if self.has_text { SqlValue::Text("Hello".into()) } else { SqlValue::Null },
            SqlValue::Int(self.frame_mipmap),
            if self.has_3d { SqlValue::Blob(vec![1, 2]) } else { SqlValue::Null },
        ]
        .into_iter()
        .chain((0..3).map(|i| self.color_reduction.map_or(SqlValue::Null, |color| SqlValue::Int(color[i]))))
        .chain([
            SqlValue::Int(i64::from(self.animation_uuid.is_some())),
            self.animation_uuid.map_or(SqlValue::Null, |uuid| SqlValue::Text(uuid.into())),
            SqlValue::Int(self.timeline_mipmap),
            SqlValue::Int(self.timeline_offset_x),
            SqlValue::Int(self.resizable_mipmap),
            SqlValue::Int(if self.pose_3d { 2 } else { 0 }),
            SqlValue::Int(if self.pose_3d { 6 } else { 0 }),
            self.resizable_info.clone().map_or(SqlValue::Null, SqlValue::Blob),
        ])
        .collect()
    }
}

const LAYER_SCHEMA: &str = "CREATE TABLE Layer(MainId INTEGER, LayerName TEXT, LayerFolder INTEGER, LayerFirstChildIndex INTEGER, LayerNextIndex INTEGER, LayerComposite INTEGER, LayerOpacity INTEGER, LayerClip INTEGER, LayerVisibility INTEGER, LayerLock INTEGER, LayerSelect INTEGER, OutputAttribute INTEGER, LayerOffsetX INTEGER, LayerOffsetY INTEGER, LayerRenderMipmap INTEGER, LayerLayerMaskMipmap INTEGER, LayerUsePaletteColor INTEGER, LayerPaletteRed INTEGER, LayerPaletteGreen INTEGER, LayerPaletteBlue INTEGER, DrawColorEnable INTEGER, DrawColorMainRed INTEGER, DrawColorMainGreen INTEGER, DrawColorMainBlue INTEGER, DrawColorSubRed INTEGER, DrawColorSubGreen INTEGER, DrawColorSubBlue INTEGER, MonochromeFillInfo BLOB, FilterLayerInfo BLOB, GradationFillInfo BLOB, LayerEffectInfo BLOB, TextLayerString TEXT, ComicFrameLineMipmap INTEGER, Layer3DObjectInfo BLOB, LayerColorTypeIndex INTEGER, LayerColorTypeBlackChecked INTEGER, LayerColorTypeWhiteChecked INTEGER, AnimationFolder INTEGER, LayerUuid TEXT, TimeLineOriginalMipmap INTEGER, TimeLineRenderOriginalOffsetX INTEGER, ResizableOriginalMipmap INTEGER, Manager3DOd INTEGER, FirstLayerObject INTEGER, ResizableImageInfo BLOB)";

struct ClipBuilder {
    unit: i64,
    width: f64,
    height: f64,
    dpi: f64,
    root_folder: i64,
    preview_png: Option<Vec<u8>>,
    layers: Vec<TestLayer>,
    mipmaps: Vec<(i64, i64)>,
    mipmap_infos: Vec<(i64, i64)>,
    offscreens: Vec<(i64, Vec<u8>, Vec<u8>)>,
    extas: Vec<(Vec<u8>, Vec<u8>)>,
    vector_layer_ids: Vec<i64>,
    tables: Vec<(&'static str, &'static str, Vec<Vec<SqlValue>>)>,
}

impl ClipBuilder {
    fn new(width: u32, height: u32, dpi: f64) -> Self {
        Self {
            unit: 0,
            width: f64::from(width),
            height: f64::from(height),
            dpi,
            root_folder: 1,
            preview_png: None,
            layers: Vec::new(),
            mipmaps: Vec::new(),
            mipmap_infos: Vec::new(),
            offscreens: Vec::new(),
            extas: Vec::new(),
            vector_layer_ids: Vec::new(),
            tables: Vec::new(),
        }
    }

    fn add_raster(&mut self, id: i64, width: u32, height: u32, blocks: &[Option<Vec<u8>>], is_mask: bool, default_white: bool) {
        self.add_packed(id, width, height, blocks, if is_mask { 0 } else { 4 }, default_white, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_packed(&mut self, id: i64, width: u32, height: u32, blocks: &[Option<Vec<u8>>], second_channels: u32, default_white: bool, bit_packed: bool) {
        let grid_w = width.div_ceil(256).max(1);
        let grid_h = height.div_ceil(256).max(1);
        let attr = make_offscreen_attr(
            width,
            height,
            grid_w,
            grid_h,
            default_white,
            1,
            second_channels,
            bit_packed,
        );
        let key = format!("exta_{id}").into_bytes();
        self.mipmaps.push((id, id));
        self.mipmap_infos.push((id, id));
        self.offscreens.push((id, key.clone(), attr));
        self.extas.push((key, make_block_stream(blocks, true)));
    }

    fn build(self) -> Vec<u8> {
        let mut tables: Vec<(&str, &str, Vec<Vec<SqlValue>>)> = vec![
            (
                "Canvas",
                "CREATE TABLE Canvas(CanvasUnit INTEGER, CanvasWidth REAL, CanvasHeight REAL, CanvasResolution REAL, CanvasRootFolder INTEGER)",
                vec![vec![
                    SqlValue::Int(self.unit),
                    SqlValue::Real(self.width),
                    SqlValue::Real(self.height),
                    SqlValue::Real(self.dpi),
                    SqlValue::Int(self.root_folder),
                ]],
            ),
            ("Layer", LAYER_SCHEMA, self.layers.iter().map(TestLayer::row).collect()),
            (
                "Mipmap",
                "CREATE TABLE Mipmap(MainId INTEGER, BaseMipmapInfo INTEGER)",
                self.mipmaps.into_iter().map(|(a, b)| vec![SqlValue::Int(a), SqlValue::Int(b)]).collect(),
            ),
            (
                "MipmapInfo",
                "CREATE TABLE MipmapInfo(MainId INTEGER, Offscreen INTEGER)",
                self.mipmap_infos.into_iter().map(|(a, b)| vec![SqlValue::Int(a), SqlValue::Int(b)]).collect(),
            ),
            (
                "Offscreen",
                "CREATE TABLE Offscreen(MainId INTEGER, BlockData BLOB, Attribute BLOB)",
                self.offscreens.into_iter().map(|(id, k, a)| vec![SqlValue::Int(id), SqlValue::Blob(k), SqlValue::Blob(a)]).collect(),
            ),
        ];
        if let Some(png) = self.preview_png {
            tables.push((
                "CanvasPreview",
                "CREATE TABLE CanvasPreview(ImageData BLOB)",
                vec![vec![SqlValue::Blob(png)]],
            ));
        }
        if !self.vector_layer_ids.is_empty() {
            tables.push((
                "VectorObjectList",
                "CREATE TABLE VectorObjectList(LayerId INTEGER)",
                self.vector_layer_ids.into_iter().map(|id| vec![SqlValue::Int(id)]).collect(),
            ));
        }
        tables.extend(self.tables);
        let sqli = test_database(&tables);
        let refs: Vec<(&[u8], Vec<u8>)> = self.extas.iter().map(|(k, v)| (k.as_slice(), v.clone())).collect();
        make_clip_file(&sqli, &refs)
    }
}

fn mixer_string(strings: &mut Vec<String>, text: &str) -> [u8; 4] {
    let at = strings.iter().position(|s| s == text).unwrap_or_else(|| {
        strings.push(text.into());
        strings.len() - 1
    });
    (at as u32).to_le_bytes()
}

#[derive(Clone, Copy, PartialEq)]
enum MixerLayout { Sequential, Offsets }

type MixerAttrs<'a> = &'a [(&'a str, &'a str)];

fn mixer_node(strings: &mut Vec<String>, layout: MixerLayout, name: &str, kind: &str, attrs: MixerAttrs<'_>, value: Vec<u8>, children: Vec<Vec<u8>>) -> Vec<u8> {
    let attrs_at = 20 + value.len();
    let mut out = match layout {
        MixerLayout::Sequential => Vec::new(),
        MixerLayout::Offsets => [16, attrs_at, attrs_at + 4 + 8 * attrs.len()].iter().flat_map(|&v| (v as u32).to_le_bytes()).collect(),
    };
    out.extend(mixer_string(strings, name));
    out.extend(mixer_string(strings, kind));
    out.extend(value);
    out.extend((attrs.len() as u32).to_le_bytes());
    for (key, val) in attrs {
        out.extend(mixer_string(strings, key));
        out.extend(mixer_string(strings, val));
    }
    out.extend((children.len() as u32).to_le_bytes());
    out.extend(children.concat());
    out
}

type CelClip<'a> = ([f64; 3], &'a [(f64, &'a str)]);

fn cel_track_mixer(layout: MixerLayout, clips: &[CelClip<'_>]) -> Vec<u8> {
    let mut strings = Vec::new();
    let node = |strings: &mut Vec<String>, name: &str, kind: &str, attrs: MixerAttrs<'_>, value: Vec<u8>, children: Vec<Vec<u8>>| mixer_node(strings, layout, name, kind, attrs, value, children);
    let sequential = layout == MixerLayout::Sequential;
    let (scalar, array, magic) = if sequential { ("Single", "Single[]", b"cmt 0100binc") } else { ("Double", "Double[]", b"cmt 0110binc") };
    let real = |v: f64| if sequential { (v as f32).to_le_bytes().to_vec() } else { v.to_le_bytes().to_vec() };
    let number = |strings: &mut Vec<String>, name: &str, v: f64| node(strings, name, scalar, &[], real(v), Vec::new());
    let mut clip_nodes = Vec::new();
    for &([start, end, motion_start], keys) in clips {
        let span = |strings: &mut Vec<String>, name: &str, from: f64| {
            let children = vec![number(strings, "Start", from), number(strings, "End", from + end - start), number(strings, "Rate", 60.0)];
            node(strings, name, "null", &[], Vec::new(), children)
        };
        let (time, motion) = (span(&mut strings, "TimeClip", start), span(&mut strings, "MotionClip", motion_start));
        let blend = node(&mut strings, "BlendEnable", "Byte", &[], vec![0], Vec::new());
        let mut frames = (keys.len() as u32).to_le_bytes().to_vec();
        let mut tags = frames.clone();
        for &(frame, tag) in keys {
            frames.extend(real(frame));
            tags.extend(mixer_string(&mut strings, tag));
        }
        let curve_children = vec![node(&mut strings, "Frame", array, &[], frames, Vec::new()), node(&mut strings, "Tag", "String[]", &[], tags, Vec::new())];
        let curve = node(&mut strings, "FCurve", "null", &[("Type", "ImageCelName")], Vec::new(), curve_children);
        let info = node(&mut strings, "AnimInfo", "null", &[], Vec::new(), vec![curve]);
        clip_nodes.push(node(&mut strings, "ActionNodeClip", "null", &[("Name", "")], Vec::new(), vec![time, motion, blend, info]));
    }
    let general = node(&mut strings, "General", "null", &[], Vec::new(), clip_nodes);
    let root = node(&mut strings, "celsysdocument", "null", &[], Vec::new(), vec![general]);
    let mut doc = magic.to_vec();
    doc.extend([0; 4]);
    doc.extend((strings.len() as u32).to_le_bytes());
    for text in &strings {
        doc.push(text.len() as u8);
        doc.extend(text.as_bytes());
    }
    doc.extend(root);
    let zlib = zip_compress(&doc);
    let mut packed = (zlib.len() as u32).to_le_bytes().to_vec();
    packed.extend(zlib);
    packed
}

fn make_filter_blob(index: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn make_effect_blob(edge: Option<(bool, f64, [u8; 3])>, tone: Option<bool>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some((enabled, thickness, rgb)) = edge {
        put_utf16be(&mut out, "EffectEdge");
        out.extend_from_slice(&u32::from(enabled).to_be_bytes());
        out.extend_from_slice(&thickness.to_be_bytes());
        for c in rgb {
            out.extend_from_slice(&(u32::from(c) << 24).to_be_bytes());
        }
    }
    if let Some(enabled) = tone {
        put_utf16be(&mut out, "EffectTone");
        out.extend_from_slice(&u32::from(enabled).to_be_bytes());
    }
    out
}

type ClipGradientStop = ([u8; 3], u32, u32, bool);

fn gradient_stop_data(header: u32, stops: &[ClipGradientStop]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [header, 28, stops.len() as u32, 16] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.resize(header as usize, 0);
    for &(rgb, op, pos, curved) in stops {
        for c in rgb {
            out.extend_from_slice(&(u32::from(c) * 0x0101_0101).to_be_bytes());
        }
        out.extend_from_slice(&op.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&pos.to_be_bytes());
        out.extend_from_slice(&(if curved { 4u32 } else { 2 }).to_be_bytes());
    }
    for &(_, _, _, curved) in stops {
        let points: &[(f64, f64)] = if curved { &[(0.0, 0.0), (0.25, 0.1), (0.75, 0.9), (1.0, 1.0)] } else { &[(0.0, 0.0), (1.0, 1.0)] };
        for (x, y) in points {
            out.extend_from_slice(&x.to_be_bytes());
            out.extend_from_slice(&y.to_be_bytes());
        }
    }
    out
}

fn make_gradation_blob(
    flat: Option<[u8; 3]>,
    header: u32,
    stops: &[ClipGradientStop],
    geom: Option<(u32, u32, f64, f64, f64, f64)>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    if !stops.is_empty() {
        let sec = gradient_stop_data(header, stops);
        put_utf16be(&mut out, "GradationData");
        out.extend_from_slice(&(sec.len() as u32).to_be_bytes());
        out.extend_from_slice(&sec);
    }
    if let Some(rgb) = flat {
        let mut sec = Vec::new();
        sec.extend_from_slice(&1u32.to_be_bytes());
        for c in rgb {
            sec.extend_from_slice(&(u32::from(c) << 24).to_be_bytes());
        }
        put_utf16be(&mut out, "GradationSettingAdd0001");
        out.extend_from_slice(&(sec.len() as u32).to_be_bytes());
        out.extend_from_slice(&sec);
    }
    if let Some((repeat, shape, sx, sy, ex, ey)) = geom {
        put_utf16be(&mut out, "GradationSetting");
        out.extend_from_slice(&repeat.to_be_bytes());
        out.extend_from_slice(&shape.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        for f in [0.0f64, 0.0, 0.0, sx, sy, ex, ey] {
            out.extend_from_slice(&f.to_be_bytes());
        }
    }
    out
}

fn import_clip_filter(filter_info: Vec<u8>) -> crate::PsdImportOutcome {
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut filter = TestLayer::base(2, "Correction");
    filter.filter_info = Some(filter_info);
    let mut b = ClipBuilder::new(8, 8, 72.0);
    b.layers = vec![root, filter];
    import_psd_bytes(&b.build(), "correction.clip", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap()
}

fn effect_layer<'a>(outcome: &'a crate::PsdImportOutcome, name: &str) -> &'a layer_core::EffectApplication {
    let occ = outcome
        .document
        .artwork
        .occurrences
        .iter()
        .find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o))
        .unwrap_or_else(|| panic!("missing layer {name}"));
    let OccurrenceContent::Effect(eh) = occ.content else {
        panic!("expected effect layer for {name}");
    };
    outcome.document.artwork.effects.get(eh).unwrap()
}

fn effect_param<'a>(eff: &'a layer_core::EffectApplication, key: &str) -> &'a EffectValue {
    let idx = eff.program.parameters.iter().position(|p| p.key.as_ref() == key).unwrap();
    &eff.values[idx]
}

fn effect_number(eff: &layer_core::EffectApplication, key: &str) -> f32 {
    let EffectValue::Number(v) = *effect_param(eff, key) else { panic!("expected number {key}") };
    v
}

#[test]
fn sqlite_reader_overflow_limits_and_cancellation() {
    let big_blob: Vec<u8> = (0..22_000usize).map(|i| (i % 251) as u8).collect();
    let db_bytes = test_database(&[
        ("Canvas", "CREATE TABLE Canvas(MainId INTEGER PRIMARY KEY, Blob BLOB)", vec![
            vec![SqlValue::Null, SqlValue::Blob(big_blob.clone())],
            vec![SqlValue::Null, SqlValue::Text("row2".into())],
        ]),
    ]);
    assert!(!has_csp_schema(&db_bytes));

    let sut_bytes = test_database(&[
        ("Node", "CREATE TABLE Node(Id INTEGER)", vec![]),
        ("Variant", "CREATE TABLE Variant(Id INTEGER)", vec![]),
    ]);
    assert!(has_csp_schema(&sut_bytes));

    let db = open(&db_bytes).unwrap();
    let cancel = AtomicBool::new(false);
    let table = db.table_limited("Canvas", SqliteLimits::with_budget(1 << 20), &cancel).unwrap().unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.get(&table.rows[0], "MainId"), Some(&SqlValue::Int(1)));
    assert_eq!(table.get(&table.rows[0], "Blob").and_then(SqlValue::as_blob), Some(big_blob.as_slice()));

    let tight_rows = SqliteLimits { max_rows: 1, max_payload_bytes: 1 << 20, max_value_bytes: 1 << 20, max_live_bytes: 1 << 20 };
    assert_eq!(db.table_limited("Canvas", tight_rows, &cancel), Err(SqliteReadError::LimitExceeded));

    let tight_payload = SqliteLimits { max_rows: 10, max_payload_bytes: 4096, max_value_bytes: 1 << 20, max_live_bytes: 1 << 20 };
    assert_eq!(db.table_limited("Canvas", tight_payload, &cancel), Err(SqliteReadError::LimitExceeded));

    let tight_value = SqliteLimits { max_rows: 10, max_payload_bytes: 1 << 20, max_value_bytes: 4096, max_live_bytes: 1 << 20 };
    assert_eq!(db.table_limited("Canvas", tight_value, &cancel), Err(SqliteReadError::LimitExceeded));

    let mut looped = db_bytes.clone();
    let last_overflow_page = looped.len() / 16384;
    let link_at = (last_overflow_page - 1) * 16384;
    looped[link_at..link_at + 4].copy_from_slice(&(last_overflow_page as u32).to_be_bytes());
    let looped_rows = open(&looped).unwrap().table_limited("Canvas", SqliteLimits::with_budget(1 << 20), &cancel).unwrap().unwrap().rows;
    assert_eq!(looped_rows.len(), 1, "a row whose overflow chain goes on past its payload is dropped");

    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(db.table_limited("Canvas", SqliteLimits::with_budget(1 << 20), &cancel), Err(SqliteReadError::Cancelled));
}

#[test]
fn container_sniff_and_corruption_errors() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    assert!(sniff_clip(b"CSFCHUNK\0\0\0\0"));
    assert!(!sniff_clip(b"8BPS\0\x01"));
    assert!(!sniff_clip(b"SQLite format 3\0"));
    assert!(!sniff_clip(b"CSF"));

    let mut bad_tag = vec![0u8; 40];
    bad_tag[..8].copy_from_slice(CLIP_MAGIC);
    bad_tag[24..28].copy_from_slice(b"NOPE");
    assert!(matches!(import_psd_bytes(&bad_tag, "bad.clip", &limits, &cancel), Err(PsdImportError::Parse(_))));

    let mut truncated = Vec::new();
    truncated.extend_from_slice(CLIP_MAGIC);
    truncated.extend_from_slice(&[0u8; 16]);
    truncated.extend_from_slice(b"CHNKSQLi");
    truncated.extend_from_slice(&500u64.to_be_bytes());
    truncated.extend_from_slice(&[0u8; 8]);
    assert!(matches!(import_psd_bytes(&truncated, "trunc.clip", &limits, &cancel), Err(PsdImportError::Parse(_))));

    let mut no_sqli = Vec::new();
    no_sqli.extend_from_slice(CLIP_MAGIC);
    no_sqli.extend_from_slice(&[0u8; 16]);
    no_sqli.extend_from_slice(&make_chunk(b"Head", &[0u8; 4]));
    no_sqli.extend_from_slice(&make_chunk(b"Foot", &[]));
    assert!(matches!(import_psd_bytes(&no_sqli, "empty.clip", &limits, &cancel), Err(PsdImportError::Parse(_))));

    let stream = make_block_stream(&[None, Some(vec![1, 2, 3])], true);
    let parsed = parse_exta_blocks(&stream, &cancel).unwrap().unwrap();
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].is_none());
    assert_eq!(parsed[1], Some(&[1u8, 2, 3][..]));
}

#[test]
fn clip_raster_tiles_masks_folders_blends_locks_and_preview_import() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    let mut b = ClipBuilder::new(300, 280, 300.0);
    b.preview_png = Some(make_png_rgba(150, 140, [40, 120, 200, 180]));

    b.add_raster(10, 300, 280, &[None, None, None, Some(compress_rgba_tile([200, 50, 30, 255]))], false, false);
    b.add_raster(11, 300, 280, &[Some(compress_mask_tile(128)), None, None, None], true, true);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let mut folder = TestLayer::base(2, "Pass Group");
    folder.folder = 17;
    folder.composite = 30;
    folder.first_child = 3;
    folder.next = 6;

    let mut paint = TestLayer::base(3, "Tiled Paint");
    paint.opacity = 128;
    paint.clip = 1;
    paint.lock = 17;
    paint.visibility = 3;
    paint.select = 0;
    paint.offset_x = 10;
    paint.offset_y = 20;
    paint.render_mipmap = 10;
    paint.mask_mipmap = 11;
    paint.use_palette = 1;
    paint.palette_rgb = [i64::from(u32::MAX), 0, 0];
    paint.next = 4;

    let mut draft = TestLayer::base(4, "Draft Notes");
    draft.output_attribute = 1;
    draft.render_mipmap = 12;
    draft.next = 5;

    let mut glow = TestLayer::base(5, "Glow Dodge");
    glow.composite = 10;
    glow.opacity = 128;
    glow.render_mipmap = 12;

    let mut add_glow = TestLayer::base(6, "Add Glow");
    add_glow.composite = 12;
    add_glow.render_mipmap = 12;
    add_glow.next = 7;

    let mut darker = TestLayer::base(7, "Darker Color");
    darker.composite = 6;
    darker.render_mipmap = 12;
    darker.next = 8;

    let mut unknown_blend = TestLayer::base(8, "Future Blend");
    unknown_blend.composite = 99;
    unknown_blend.render_mipmap = 12;

    b.layers = vec![root, folder, paint, draft, glow, add_glow, darker, unknown_blend];
    let clip_bytes = b.build();

    let outcome = import_psd_bytes(&clip_bytes, "artwork.clip", &limits, &cancel).unwrap();
    let comp = outcome.document.composition();
    assert_eq!(comp.size, [300, 280]);
    assert_eq!(comp.resolution.map(|r| r.pixels_per_inch()[0].round() as u32), Some(300));
    assert_eq!(outcome.report.extras.labels, 1);

    let occs: Vec<_> = outcome.document.artwork.occurrences.iter().map(|(_, _, o)| o).collect();
    let tiled = occs.iter().find(|o| o.name.as_ref() == "Tiled Paint").unwrap();
    assert!(tiled.visible);
    assert!(tiled.locked);
    assert!(tiled.alpha_locked);
    assert!((tiled.opacity - 128.0 / 255.0).abs() < 0.01);
    let mask = tiled.mask.as_ref().expect("mask should import");
    assert!(mask.enabled);
    assert!(!mask.linked);
    assert_eq!(sample_paint_rgba(&outcome.document, tiled, 266, 276), [200, 50, 30, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, tiled, 10, 20), [0, 0, 0, 0]);
    assert_eq!(sample_mask_u8(&outcome.document, tiled, 20, 30), 128);
    assert_eq!(sample_mask_u8(&outcome.document, tiled, 280, 270), 255);

    let draft_occ = occs.iter().find(|o| o.name.as_ref() == "Draft Notes").unwrap();
    assert!(draft_occ.visible);
    assert!(outcome.report.items_in(ReportGroup::Converted).any(|i| {
        i.kind == ReportKind::DraftLayerShown && i.layer_name.as_deref() == Some("Draft Notes") && !i.hidden
    }));

    let glow_occ = occs.iter().find(|o| o.name.as_ref() == "Glow Dodge").unwrap();
    assert_eq!((glow_occ.blend, glow_occ.opacity), (LayerBlend::GlowDodge, 128.0 / 255.0));
    assert!(!outcome.report.items.iter().any(|i| i.kind == ReportKind::FillOpacityCombined));
    let add_occ = occs.iter().find(|o| o.name.as_ref() == "Add Glow").unwrap();
    assert_eq!(add_occ.blend, LayerBlend::AddGlow);
    let darker_occ = occs.iter().find(|o| o.name.as_ref() == "Darker Color").unwrap();
    assert_eq!(darker_occ.blend, LayerBlend::DarkerColor);

    assert!(!outcome.report.items.iter().any(|i| i.kind == ReportKind::TransparencyShapesLayerOff));
    assert!(!outcome.report.items.iter().any(|i| matches!(
        i.kind,
        ReportKind::BlendModeSubstituted { original: SubstitutedBlend::DarkerColor | SubstitutedBlend::LighterColor, .. }
    )));
    assert!(outcome.report.items.iter().any(|i| matches!(
        i.kind,
        ReportKind::BlendModeSubstituted { original: SubstitutedBlend::Unknown, .. }
    )));

    let composite = outcome.saved_composite.as_ref().expect("preview should produce saved_composite");
    assert_eq!(composite.image.extent, [300, 280]);
    let mut row_buf = vec![0u8; composite.image.row_bytes()];
    composite.image.rows().read(10, &mut row_buf).unwrap();
    assert!((i16::from(row_buf[0]) - 40).abs() <= 2);
    assert!((i16::from(row_buf[1]) - 120).abs() <= 2);
    assert!((i16::from(row_buf[2]) - 200).abs() <= 2);
    assert!((i16::from(row_buf[3]) - 180).abs() <= 2);

    let flat_bytes = import_psd_flattened_image(&clip_bytes, &limits, &cancel).unwrap();
    assert_eq!(flat_bytes.image.extent, [300, 280]);
    let flat_reader = import_psd_flattened_image_from_reader(&mut Cursor::new(&clip_bytes), &limits, &cancel).unwrap();
    assert_eq!(flat_reader.image.extent, [300, 280]);

    let spool_dir = std::env::temp_dir().join(format!("capy-clip-pipe-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&spool_dir);
    let storage = StorageBudget::default();
    let pipe_outcome = import_psd_non_seekable_in(
        &mut Cursor::new(&clip_bytes),
        "pipe.clip",
        &limits,
        &cancel,
        &spool_dir,
        4096,
        storage.clone(),
        |_| -> Result<StorageFacts, String> {
            Ok(StorageFacts {
                scope: "clip-pipe-scope".into(),
                available_bytes: Some(RESERVE_HEADROOM + (clip_bytes.len() as u64) * 4),
                epoch: storage.sample_epoch(),
            })
        },
    )
    .unwrap();
    assert_eq!(pipe_outcome.document.composition().size, [300, 280]);
    let _ = std::fs::remove_dir_all(&spool_dir);

    let mut no_preview = ClipBuilder::new(64, 64, 72.0);
    let mut r = TestLayer::base(1, "Root");
    r.folder = 1;
    r.first_child = 2;
    let l = TestLayer::base(2, "Sketch");
    no_preview.layers = vec![r, l];
    let no_preview_bytes = no_preview.build();
    let no_preview_out = import_psd_bytes(&no_preview_bytes, "no_preview.clip", &limits, &cancel).unwrap();
    assert!(no_preview_out.saved_composite.is_none());
    assert!(matches!(
        import_psd_flattened_image(&no_preview_bytes, &limits, &cancel),
        Err(PsdImportError::NoMergedImage)
    ));
}

#[test]
fn a_page_measured_in_millimetres_or_inches_opens_at_its_pixel_size() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    let page = |unit: i64, width: f64, height: f64, root_extent: Option<(u32, u32)>| {
        let mut b = ClipBuilder::new(1, 1, 254.0);
        (b.unit, b.width, b.height) = (unit, width, height);
        b.preview_png = Some(make_png_rgba(4, 4, [10, 20, 30, 255]));
        let mut root = TestLayer::base(1, "Root");
        root.folder = 1;
        root.first_child = 2;
        if let Some((w, h)) = root_extent {
            b.add_raster(9, w, h, &[None], false, false);
            root.render_mipmap = 9;
        }
        b.layers = vec![root, TestLayer::base(2, "Ink")];
        b.build()
    };
    for (unit, width, height, root_extent, expected) in [
        (2, 10.0, 20.0, None, [100, 200]),
        (1, 1.0, 2.0, None, [100, 200]),
        (3, 0.5, 1.0, None, [127, 254]),
        (2, 10.0, 20.0, Some((100, 201)), [100, 201]),
    ] {
        let bytes = page(unit, width, height, root_extent);
        let outcome = import_psd_bytes(&bytes, "page.clip", &limits, &cancel).unwrap();
        let comp = outcome.document.composition();
        assert_eq!(comp.size, expected, "unit {unit}");
        assert_eq!(comp.resolution.map(|r| r.pixels_per_inch()[0].round() as u32), Some(254));
        assert_eq!(outcome.saved_composite.unwrap().image.extent, expected);
        if root_extent.is_none() {
            assert_eq!(import_psd_flattened_image(&bytes, &limits, &cancel).unwrap().image.extent, expected);
        }
    }
    assert!(matches!(
        import_psd_bytes(&page(9, 10.0, 20.0, None), "page.clip", &limits, &cancel),
        Err(PsdImportError::Parse(_))
    ));
}

#[test]
fn clip_corrections_fills_gradients_effects_and_non_raster_layers() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    let mut b = ClipBuilder::new(128, 128, 72.0);
    b.add_raster(50, 128, 128, &[Some(compress_rgba_tile([120, 80, 40, 255]))], false, false);

    let mut bc_payload = Vec::new();
    bc_payload.extend_from_slice(&(-25i32).to_be_bytes());
    bc_payload.extend_from_slice(&40i32.to_be_bytes());

    let mut levl_payload = Vec::new();
    for ch in [
        [6400u16, 19520, 58880, 2560, 61440],
        [3840u16, 43520, 56320, 1280, 64000],
        [0u16, 32768, 65535, 0, 65535],
        [0u16, 32768, 65535, 0, 65535],
    ] {
        for v in ch {
            levl_payload.extend_from_slice(&v.to_be_bytes());
        }
    }

    let mut curv_payload = vec![0u8; 4 * 130];
    curv_payload[0..2].copy_from_slice(&3u16.to_be_bytes());
    for (i, (x, y)) in [(0u16, 0u16), (32768, 45000), (65535, 65535)].into_iter().enumerate() {
        curv_payload[2 + i * 4..4 + i * 4].copy_from_slice(&x.to_be_bytes());
        curv_payload[4 + i * 4..6 + i * 4].copy_from_slice(&y.to_be_bytes());
    }

    let mut hsl_payload = Vec::new();
    for v in [-30i32, 20, -10] {
        hsl_payload.extend_from_slice(&v.to_be_bytes());
    }

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let mut l_bc = TestLayer::base(2, "BC");
    l_bc.filter_info = Some(make_filter_blob(1, &bc_payload));
    l_bc.next = 3;

    let mut l_lvl = TestLayer::base(3, "Levels");
    l_lvl.filter_info = Some(make_filter_blob(2, &levl_payload));
    l_lvl.next = 4;

    let mut l_curv = TestLayer::base(4, "Curves");
    l_curv.filter_info = Some(make_filter_blob(3, &curv_payload));
    l_curv.next = 5;

    let mut l_hsl = TestLayer::base(5, "HSL");
    l_hsl.filter_info = Some(make_filter_blob(4, &hsl_payload));
    l_hsl.next = 6;

    let mut l_inv = TestLayer::base(6, "Invert");
    l_inv.filter_info = Some(make_filter_blob(6, &[]));
    l_inv.next = 7;

    let mut l_unsup_flt = TestLayer::base(7, "Color Balance");
    l_unsup_flt.filter_info = Some(make_filter_blob(5, &[]));
    l_unsup_flt.next = 8;

    let mut l_solid = TestLayer::base(8, "Solid Fill");
    l_solid.draw_color_enable = 1;
    l_solid.draw_color_rgb = [i64::from(u32::MAX), 0, i64::from(u32::MAX)];
    l_solid.paper_fill = true;
    l_solid.next = 9;

    let mut l_flat_grad = TestLayer::base(9, "Flat Grad");
    l_flat_grad.gradation_info = Some(make_gradation_blob(Some([10, 200, 30]), 16, &[], None));
    l_flat_grad.next = 10;

    let mut l_lin_grad = TestLayer::base(10, "Linear Grad");
    l_lin_grad.gradation_info = Some(make_gradation_blob(
        None,
        16,
        &[([255, 0, 0], u32::MAX, 0, false), ([0, 0, 255], u32::MAX / 2, 32768, false)],
        Some((0, 0, 0.0, 0.0, 128.0, 128.0)),
    ));
    l_lin_grad.next = 11;

    let mut l_rep_grad = TestLayer::base(11, "Repeat Grad");
    l_rep_grad.gradation_info = Some(make_gradation_blob(
        None,
        16,
        &[([255, 0, 0], u32::MAX, 0, false), ([0, 255, 0], u32::MAX, 32768, false)],
        Some((1, 0, 0.0, 0.0, 64.0, 0.0)),
    ));
    l_rep_grad.render_mipmap = 50;
    l_rep_grad.next = 12;

    let mut l_bad_grad = TestLayer::base(12, "Malformed Grad");
    l_bad_grad.gradation_info = Some(vec![0, 1, 2]);
    l_bad_grad.next = 13;

    let mut l_fx = TestLayer::base(13, "Border + Tone");
    l_fx.render_mipmap = 50;
    l_fx.effect_info = Some(make_effect_blob(Some((true, 4.0, [255, 255, 0])), Some(true)));
    l_fx.next = 14;

    let mut l_fx_off = TestLayer::base(14, "Border Off");
    l_fx_off.render_mipmap = 50;
    l_fx_off.effect_info = Some(make_effect_blob(Some((false, 4.0, [255, 0, 0])), Some(false)));
    l_fx_off.next = 15;

    let mut l_text_px = TestLayer::base(15, "Text Px");
    l_text_px.has_text = true;
    l_text_px.render_mipmap = 50;
    l_text_px.next = 16;

    let mut l_text_empty = TestLayer::base(16, "Text Empty");
    l_text_empty.has_text = true;
    l_text_empty.next = 17;

    let mut l_vec_px = TestLayer::base(17, "Vec Px");
    l_vec_px.render_mipmap = 50;
    b.vector_layer_ids.push(17);
    l_vec_px.next = 18;

    let mut l_vec_empty = TestLayer::base(18, "Vec Empty");
    b.vector_layer_ids.push(18);
    l_vec_empty.next = 21;

    let mut l_3d_px = TestLayer::base(21, "3D Px");
    l_3d_px.has_3d = true;
    l_3d_px.render_mipmap = 50;
    l_3d_px.next = 22;

    let mut l_3d_empty = TestLayer::base(22, "3D Empty");
    l_3d_empty.has_3d = true;

    b.layers = vec![
        root, l_bc, l_lvl, l_curv, l_hsl, l_inv, l_unsup_flt, l_solid, l_flat_grad, l_lin_grad,
        l_rep_grad, l_bad_grad, l_fx, l_fx_off, l_text_px, l_text_empty, l_vec_px, l_vec_empty,
        l_3d_px, l_3d_empty,
    ];
    let clip_bytes = b.build();
    let outcome = import_psd_bytes(&clip_bytes, "features.clip", &limits, &cancel).unwrap();

    let effect_by_name = |name: &str| effect_layer(&outcome, name);

    let bc_fx = effect_by_name("BC");
    assert_eq!(bc_fx.program.id.as_ref(), "brightness_contrast");
    let EffectValue::Number(bc_b) = *effect_param(bc_fx, "brightness") else { panic!("expected brightness") };
    let EffectValue::Number(bc_c) = *effect_param(bc_fx, "contrast") else { panic!("expected contrast") };
    assert!(bc_b < -0.1, "negative Clip brightness must stay negative, got {bc_b}");
    assert!(bc_c > 0.1, "positive Clip contrast must stay positive, got {bc_c}");

    let lvl_fx = effect_by_name("Levels");
    assert_eq!(lvl_fx.program.id.as_ref(), "levels");
    let EffectValue::Number(lvl_b) = *effect_param(lvl_fx, "black") else { panic!("expected levels black") };
    let EffectValue::Number(lvl_w) = *effect_param(lvl_fx, "white") else { panic!("expected levels white") };
    let EffectValue::Number(lvl_ob) = *effect_param(lvl_fx, "output_black") else { panic!("expected levels output_black") };
    let EffectValue::Number(lvl_ow) = *effect_param(lvl_fx, "output_white") else { panic!("expected levels output_white") };
    let EffectValue::Number(lvl_g) = *effect_param(lvl_fx, "gamma") else { panic!("expected levels gamma") };
    assert!((lvl_b - 25.0 / 255.0).abs() < 0.005, "unexpected levels black {lvl_b}");
    assert!((lvl_w - 230.0 / 255.0).abs() < 0.005, "unexpected levels white {lvl_w}");
    assert!((lvl_ob - 10.0 / 255.0).abs() < 0.005, "unexpected levels output_black {lvl_ob}");
    assert!((lvl_ow - 240.0 / 255.0).abs() < 0.005, "unexpected levels output_white {lvl_ow}");
    assert!((lvl_g - 2.0).abs() < 0.02, "unexpected levels gamma {lvl_g}");
    let EffectValue::Number(red_b) = *effect_param(lvl_fx, "red_black") else { panic!("expected red_black") };
    let EffectValue::Number(red_w) = *effect_param(lvl_fx, "red_white") else { panic!("expected red_white") };
    let EffectValue::Number(red_g) = *effect_param(lvl_fx, "red_gamma") else { panic!("expected red_gamma") };
    assert!((red_b - 15.0 / 255.0).abs() < 0.005, "unexpected red_black {red_b}");
    assert!((red_w - 220.0 / 255.0).abs() < 0.005, "unexpected red_white {red_w}");
    assert!((red_g - 0.41).abs() < 0.03, "unexpected red_gamma {red_g}");

    let curv_fx = effect_by_name("Curves");
    assert_eq!(curv_fx.program.id.as_ref(), "curves");
    let EffectValue::Curve(ref rgb_curve) = *effect_param(curv_fx, "rgb") else { panic!("expected rgb curve") };
    assert!(rgb_curve.iter().any(|pt| pt[0] > 0.3 && pt[0] < 0.7 && pt[1] > pt[0] + 0.05));

    let hsl_fx = effect_by_name("HSL");
    assert_eq!(hsl_fx.program.id.as_ref(), "hue_saturation");
    let EffectValue::Number(h_val) = *effect_param(hsl_fx, "hue") else { panic!("expected hue") };
    let EffectValue::Number(s_val) = *effect_param(hsl_fx, "saturation") else { panic!("expected sat") };
    let EffectValue::Number(l_val) = *effect_param(hsl_fx, "lightness") else { panic!("expected light") };
    assert!(h_val < 0.0 && s_val > 0.0 && l_val < 0.0);

    assert_eq!(effect_by_name("Invert").program.id.as_ref(), "invert");

    let solid_fx = effect_by_name("Solid Fill");
    assert_eq!(solid_fx.program.id.as_ref(), "solid_color");
    let EffectValue::Color(solid_rgb) = *effect_param(solid_fx, "color") else { panic!("expected color") };
    assert!(solid_rgb.rgba[0] > 0.9 && solid_rgb.rgba[1] < 0.1 && solid_rgb.rgba[2] > 0.9);

    let flat_fx = effect_by_name("Flat Grad");
    assert_eq!(flat_fx.program.id.as_ref(), "solid_color");
    let EffectValue::Color(flat_rgb) = *effect_param(flat_fx, "color") else { panic!("expected flat color") };
    assert!(flat_rgb.rgba[1] > 0.7 && flat_rgb.rgba[0] < 0.15);

    let grad_fx = effect_by_name("Linear Grad");
    assert_eq!(grad_fx.program.id.as_ref(), "gradient_fill");

    let has_kind = |pred: &dyn Fn(&ReportKind) -> bool| outcome.report.items.iter().any(|i| pred(&i.kind));
    assert!(has_kind(&|k| *k == ReportKind::CloseMatchBrightnessContrast));
    assert!(has_kind(&|k| *k == ReportKind::CloseMatchCurves));
    assert!(has_kind(&|k| *k == ReportKind::CloseMatchHueSaturation));
    assert!(has_kind(&|k| matches!(k, ReportKind::UnsupportedAdjustment { key } if key == "blnc")));
    assert!(has_kind(&|k| *k == ReportKind::GradientFillAsPixels));
    assert!(has_kind(&|k| matches!(k, ReportKind::UnsupportedFillWithoutPixels { key } if key == "GdFl")));
    assert!(has_kind(&|k| *k == ReportKind::ToneEffect));
    assert!(has_kind(&|k| *k == ReportKind::TextAsPixels));
    assert!(has_kind(&|k| *k == ReportKind::TextWithoutPixels));
    assert!(has_kind(&|k| *k == ReportKind::ShapeAsPixels));
    assert!(has_kind(&|k| *k == ReportKind::VectorWithoutPixels));
    assert!(has_kind(&|k| *k == ReportKind::ThreeDAsPixels));
    assert!(has_kind(&|k| *k == ReportKind::ThreeDWithoutPixels));
    assert!(!has_kind(&|k| matches!(k, ReportKind::UnrecognizedLayerData { .. } | ReportKind::UnrecognizedLayerDataKeptPixels { .. })));

    assert!(!outcome.report.items.iter().any(|i| i.layer_name.as_deref() == Some("Border Off")));
    let border_tone_rows: Vec<&ReportKind> = outcome.report.items_in(ReportGroup::NotImported)
        .filter(|i| i.layer_name.as_deref() == Some("Border + Tone"))
        .map(|i| &i.kind)
        .collect();
    assert_eq!(border_tone_rows, [&ReportKind::ToneEffect]);
    assert!(outcome.report.items_in(ReportGroup::Converted).any(|i| {
        i.kind == ReportKind::BorderAsLayer && i.layer_name.as_deref() == Some("Border + Tone")
    }));
}

#[test]
fn clip_border_draws_as_an_outline_layer_below_its_source() {
    const N: usize = 256 * 256;
    let mut raw = vec![0u8; 5 * N];
    for y in 100..110 {
        for x in 100..110 {
            raw[y * 256 + x] = 255;
            let b = N + (y * 256 + x) * 4;
            raw[b..b + 4].copy_from_slice(&[0, 0, 200, 255]);
        }
    }
    for x in 100..105 {
        raw[110 * 256 + x] = 40;
        let b = N + (110 * 256 + x) * 4;
        raw[b..b + 4].copy_from_slice(&[0, 0, 200, 255]);
    }
    let mask: Vec<u8> = (0..N).map(|i| if i % 256 < 105 { 255 } else { 0 }).collect();
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_raster(10, 256, 256, &[Some(zip_compress(&raw))], false, false);
    b.add_raster(11, 256, 256, &[Some(zip_compress(&mask))], true, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut ink = TestLayer::base(2, "Ink");
    ink.render_mipmap = 10;
    ink.mask_mipmap = 11;
    ink.visibility = 3;
    ink.opacity = 128;
    ink.effect_info = Some(make_effect_blob(Some((true, 3.0, [255, 0, 0])), None));
    b.layers = vec![root, ink];
    let outcome = import_psd_bytes(&b.build(), "border.clip", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();

    let doc = &outcome.document;
    let find = |name: &str| {
        doc.artwork.occurrences.iter().find_map(|(h, _, o)| (o.name.as_ref() == name).then_some((h, o))).unwrap()
    };
    let (ink_handle, ink_occ) = find("Ink");
    let (border_handle, border) = find("Ink Border");
    let stack = doc.artwork.stacks.iter().find_map(|(_, _, s)| s.entries.contains(&ink_handle).then_some(s)).unwrap();
    assert_eq!(stack.entries, [ink_handle, border_handle]);
    assert_eq!(border.opacity, ink_occ.opacity);
    assert_eq!(sample_paint_rgba(doc, ink_occ, 104, 104), [200, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, border, 104, 104)[3], 0);
    assert_eq!(sample_paint_rgba(doc, border, 104, 99), [255, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, border, 104, 97), [255, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, border, 104, 96)[3], 0);
    assert_eq!(sample_paint_rgba(doc, border, 99, 104), [255, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, border, 106, 104)[3], 0);
    assert_eq!(sample_paint_rgba(doc, border, 106, 99)[3], 0);
    assert_eq!(sample_paint_rgba(doc, border, 97, 97)[3], 0);
    assert_eq!(sample_paint_rgba(doc, border, 104, 113), [255, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, border, 104, 114)[3], 0);
    assert_eq!(
        outcome.report.items.iter().map(|i| (&i.kind, i.layer_name.as_deref())).collect::<Vec<_>>(),
        [(&ReportKind::BorderAsLayer, Some("Ink"))]
    );
}

#[test]
fn clip_brightness_contrast_follows_clip_studio_response() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&(-47i32).to_be_bytes());
    payload.extend_from_slice(&(-36i32).to_be_bytes());
    let outcome = import_clip_filter(make_filter_blob(1, &payload));
    let fx = effect_layer(&outcome, "Correction");
    assert_eq!(fx.program.id.as_ref(), "brightness_contrast");
    let (brightness, contrast) = (effect_number(fx, "brightness"), effect_number(fx, "contrast"));
    let capy = |x: f32| ((x / 255.0 - 0.5) * (contrast / 50.0).exp2() + 0.5 + brightness / 100.0) * 255.0;
    for (input, clip_studio) in [(48.0, 29.0), (60.0, 37.0), (100.0, 62.0), (128.0, 80.0), (152.0, 96.0), (158.0, 100.0)] {
        let got = capy(input);
        assert!((got - clip_studio).abs() <= 1.0, "{input} gives {got}, Clip Studio draws {clip_studio}");
    }
    assert_eq!(report_kinds(&outcome), [&ReportKind::CloseMatchBrightnessContrast]);
}

fn report_kinds(outcome: &crate::PsdImportOutcome) -> Vec<&ReportKind> {
    outcome.report.items.iter().map(|i| &i.kind).collect()
}

#[test]
fn clip_color_balance_imports_at_face_value_and_follows_clip_studio_pixels() {
    let mut payload = 1u32.to_be_bytes().to_vec();
    for level in [0i32, 0, 0, 13, -4, 3, 0, 0, 0] {
        payload.extend_from_slice(&level.to_be_bytes());
    }
    let outcome = import_clip_filter(make_filter_blob(5, &payload));
    let fx = effect_layer(&outcome, "Correction");
    assert_eq!(fx.program.id.as_ref(), "color_balance");
    assert_eq!(*effect_param(fx, "preserve_luminance"), EffectValue::Toggle(true));
    let levels = ["shadows", "midtones", "highlights"].map(|tone| ["red", "green", "blue"].map(|channel| effect_number(fx, &format!("{tone}_{channel}"))));
    assert_eq!(levels, [[0.0, 0.0, 0.0], [13.0, -4.0, 3.0], [0.0, 0.0, 0.0]]);
    let midtones = levels[1];
    let center = (midtones.iter().copied().fold(f32::MIN, f32::max) + midtones.iter().copied().fold(f32::MAX, f32::min)) / 2.0;
    for (input, clip_studio) in [([39.0f32, 37.0, 81.0], [42.0f32, 33.0, 79.0]), ([70.0, 54.0, 91.0], [75.0, 49.0, 90.0]), ([153.0, 110.0, 130.0], [158.0, 105.0, 129.0])] {
        for channel in 0..3 {
            let got = (input[channel] / 255.0).powf(((center - midtones[channel]) / 100.0).exp2()) * 255.0;
            assert!((got - clip_studio[channel]).abs() <= 2.0, "{input:?} channel {channel} gives {got}, Clip Studio draws {clip_studio:?}");
        }
    }
    assert_eq!(report_kinds(&outcome), [&ReportKind::CloseMatchColorBalance]);
}

#[test]
fn clip_posterize_and_threshold_import_as_live_filters() {
    let posterize = import_clip_filter(make_filter_blob(7, &5i32.to_be_bytes()));
    let fx = effect_layer(&posterize, "Correction");
    assert_eq!(fx.program.id.as_ref(), "posterize");
    assert_eq!(effect_number(fx, "levels"), 5.0);
    assert_eq!(report_kinds(&posterize), [&ReportKind::CloseMatchPosterize]);

    let threshold = import_clip_filter(make_filter_blob(8, &128i32.to_be_bytes()));
    let fx = effect_layer(&threshold, "Correction");
    assert_eq!(fx.program.id.as_ref(), "threshold");
    assert!((effect_number(fx, "threshold") - 128.0 / 255.0).abs() < 1e-6);
    assert_eq!(report_kinds(&threshold), [&ReportKind::CloseMatchThreshold]);
}

#[test]
fn clip_corrections_with_malformed_payloads_report_unsupported() {
    let mut undeclared = make_filter_blob(7, &5i32.to_be_bytes());
    undeclared[4..8].copy_from_slice(&0u32.to_be_bytes());
    for (filter_info, key) in [
        (make_filter_blob(5, &[0; 36]), "blnc"),
        (make_filter_blob(5, &[0; 44]), "blnc"),
        (make_filter_blob(7, &[0; 8]), "post"),
        (undeclared, "post"),
        (make_filter_blob(8, &[]), "thrs"),
    ] {
        let outcome = import_clip_filter(filter_info);
        assert_eq!(report_kinds(&outcome), [&ReportKind::UnsupportedAdjustment { key: key.into() }]);
    }
}

#[test]
fn f1_hostile_out_of_bounds_tile_refused_without_panic() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    for blocks in [
        vec![Some(compress_rgba_tile([1, 2, 3, 255])), Some(compress_rgba_tile([4, 5, 6, 255])), None, None],
        vec![Some(compress_rgba_tile([1, 2, 3, 255])), None, Some(compress_rgba_tile([4, 5, 6, 255])), None],
    ] {
        let mut b = ClipBuilder::new(64, 64, 72.0);
        let attr = make_offscreen_attr(64, 64, 2, 2, false, 1, 4, false);
        let key = b"exta_oob".to_vec();
        b.mipmaps.push((10, 10));
        b.mipmap_infos.push((10, 10));
        b.offscreens.push((10, key.clone(), attr));
        b.extas.push((key, make_block_stream(&blocks, true)));
        let mut r = TestLayer::base(1, "Root");
        r.folder = 1;
        r.first_child = 2;
        let mut l = TestLayer::base(2, "Oob");
        l.render_mipmap = 10;
        b.layers = vec![r, l];
        assert!(matches!(
            import_psd_bytes(&b.build(), "oob.clip", &limits, &cancel),
            Err(PsdImportError::Parse(_))
        ));
    }
}

#[test]
fn f2_memory_admission_sqlite_missing_overflow_preview_working_set_and_cumulative_decoded() {
    let cancel = AtomicBool::new(false);
    let mut hostile_db = test_database(&[(
        "Canvas",
        "CREATE TABLE Canvas(Data BLOB)",
        vec![vec![SqlValue::Blob(vec![7u8; 64])]],
    )]);
    let p2_off = 16_384usize;
    let cell_ptr = u16::from_be_bytes([hostile_db[p2_off + 8], hostile_db[p2_off + 9]]) as usize;
    let mut patched = Vec::new();
    let fake_len = 500_000_000_000u64;
    let mut v = fake_len;
    let mut enc = vec![(v & 0x7F) as u8];
    v >>= 7;
    while v > 0 {
        enc.push((v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    patched.extend(enc.into_iter().rev());
    patched.push(1);
    let pos = p2_off + cell_ptr;
    hostile_db[pos..pos + patched.len()].copy_from_slice(&patched);
    let db = open(&hostile_db).unwrap();
    let table = db
        .table_limited("Canvas", SqliteLimits::with_budget(u64::MAX), &cancel)
        .unwrap()
        .unwrap();
    assert!(table.rows.is_empty());

    let preview_16m = make_png_rgba_uncompressed(2048, 2048, [10, 20, 30, 255]);
    assert!(preview_16m.len() > (16 << 20));
    let mut peak_b = ClipBuilder::new(16, 16, 72.0);
    peak_b.preview_png = Some(preview_16m);
    let mut peak_root = TestLayer::base(1, "Root");
    peak_root.folder = 1;
    peak_root.first_child = 2;
    let peak_leaf = TestLayer::base(2, "Empty");
    peak_b.layers = vec![peak_root, peak_leaf];
    let peak_clip = peak_b.build();
    let mut peak_limits = PsdImportLimits::default();
    peak_limits.project.raster_bytes = 24 << 20;
    let peak_idx = scan_source(&peak_clip, peak_limits.max_file_bytes, &cancel).unwrap();
    let peak_err = build_psd_from_clip(&peak_clip, &peak_idx, &peak_limits, &cancel).err();
    assert!(matches!(
        peak_err,
        Some(PsdImportError::MemoryLimitExceeded { estimated_bytes, budget_bytes })
        if budget_bytes == (24 << 20) && estimated_bytes > budget_bytes
    ), "24 MiB headroom must refuse a 16 MiB preview BLOB before allocating it: {peak_err:?}");
    let flat_err = import_psd_flattened_image(&peak_clip, &peak_limits, &cancel)
        .expect_err("24 MiB headroom must also refuse flattened preview peak");
    assert!(matches!(
        flat_err,
        PsdImportError::MemoryLimitExceeded { estimated_bytes, budget_bytes }
        if budget_bytes == (24 << 20) && estimated_bytes > budget_bytes
    ), "unexpected flattened error: {flat_err:?}");
    let mut wide_b = ClipBuilder::new(8192, 256, 72.0);
    wide_b.preview_png = Some(make_png_rgba_uncompressed(64, 64, [10, 20, 30, 255]));
    let mut wide_root = TestLayer::base(1, "Root");
    wide_root.folder = 1;
    wide_root.first_child = 2;
    wide_b.layers = vec![wide_root, TestLayer::base(2, "Empty")];
    let mut wide_limits = PsdImportLimits::default();
    wide_limits.project.raster_bytes = (8 << 20) + (128 << 10);
    let (preview, output, band, tile, resampled_row) = (64 * 64 * 4, 8192 * 256 * 4, 8192 * 4 * 256, 256 * 256 * 4, 8192 * 4);
    let wide_err = import_psd_flattened_image(&wide_b.build(), &wide_limits, &cancel).err();
    assert!(matches!(
        wide_err,
        Some(PsdImportError::MemoryLimitExceeded { estimated_bytes, budget_bytes })
        if estimated_bytes == preview + output + band + tile + resampled_row && budget_bytes == (8 << 20) + (128 << 10)
    ), "the flattened import admits the preview, row band, tile and output together before building: {wide_err:?}");
    let mut roomy_limits = PsdImportLimits::default();
    roomy_limits.project.raster_bytes = 96 << 20;
    let roomy_outcome = import_psd_bytes(&peak_clip, "peak_preview.clip", &roomy_limits, &cancel).unwrap();
    assert!(roomy_outcome.saved_composite.is_some(), "16 MiB preview must decode cleanly when headroom covers peak");

    let blob_db = test_database(&[("CanvasPreview", "CREATE TABLE CanvasPreview(ImageData BLOB)", vec![vec![SqlValue::Blob(vec![9u8; 16 << 20])]])]);
    let blob_db = open(&blob_db).unwrap();
    assert_eq!(
        blob_db.table_limited("CanvasPreview", SqliteLimits::with_budget(24 << 20), &cancel).err(),
        Some(SqliteReadError::LimitExceeded),
        "the cell payload and its owned BLOB share one allowance"
    );
    assert!(blob_db.table_limited("CanvasPreview", SqliteLimits::with_budget(33 << 20), &cancel).unwrap().is_some());

    let tile_bytes = compress_rgba_tile([12, 34, 56, 255]);
    let attr = parse_offscreen_attribute(&make_offscreen_attr(256, 256, 1, 1, false, 1, 4, false)).unwrap();
    let mut inflate_admission = ClipAdmission::new(768 * 1024);
    let inflate_err = decode_clip_bitmap(
        &attr,
        &[Some(tile_bytes.as_slice())],
        tile_bytes.len() as u64,
        Packing::Color,
        None,
        Version::Psb,
        16_384,
        &mut inflate_admission,
        &cancel,
    );
    assert!(matches!(
        inflate_err,
        Err(PsdImportError::MemoryLimitExceeded { budget_bytes, .. }) if budget_bytes == 768 * 1024
    ), "two inflate buffers + bands exceed 768 KiB");
    let mut roomy_tile = ClipAdmission::new(1024 * 1024);
    assert!(decode_clip_bitmap(
        &attr,
        &[Some(tile_bytes.as_slice())],
        tile_bytes.len() as u64,
        Packing::Color,
        None,
        Version::Psb,
        16_384,
        &mut roomy_tile,
        &cancel,
    ).is_ok());

    let mut preview_b = ClipBuilder::new(512, 512, 72.0);
    preview_b.preview_png = Some(make_png_rgba(256, 256, [10, 20, 30, 255]));
    let mut pr = TestLayer::base(1, "Root");
    pr.folder = 1;
    pr.first_child = 2;
    let pl = TestLayer::base(2, "Empty");
    preview_b.layers = vec![pr, pl];
    let preview_clip = preview_b.build();
    let mut tight_preview = PsdImportLimits::default();
    tight_preview.project.raster_bytes = 900 * 1024;
    let preview_idx = scan_source(&preview_clip, tight_preview.max_file_bytes, &cancel).unwrap();
    let preview_err = build_psd_from_clip(&preview_clip, &preview_idx, &tight_preview, &cancel);
    assert!(matches!(
        preview_err,
        Err(PsdImportError::MemoryLimitExceeded { budget_bytes, .. }) if budget_bytes == 900 * 1024
    ), "preview working set must fail inside build_psd_from_clip with image decoding enabled");

    let mut multi_b = ClipBuilder::new(512, 512, 72.0);
    let solid_tile = compress_rgba_tile([128, 64, 32, 255]);
    multi_b.add_raster(10, 512, 512, &[Some(solid_tile.clone()), Some(solid_tile.clone()), Some(solid_tile.clone()), Some(solid_tile)], false, false);
    let mut mr = TestLayer::base(1, "Root");
    mr.folder = 1;
    mr.first_child = 2;
    let mut layers = vec![mr];
    for id in 2..=5 {
        let mut l = TestLayer::base(id, "Solid");
        l.render_mipmap = 10;
        if id < 5 { l.next = id + 1; }
        layers.push(l);
    }
    multi_b.layers = layers;
    let multi_clip = multi_b.build();
    let mut tight_cum = PsdImportLimits::default();
    tight_cum.project.raster_bytes = 2 * 1024 * 1024;
    let multi_idx = scan_source(&multi_clip, tight_cum.max_file_bytes, &cancel).unwrap();
    let multi_err = build_psd_from_clip(&multi_clip, &multi_idx, &tight_cum, &cancel);
    assert!(matches!(
        multi_err,
        Err(PsdImportError::MemoryLimitExceeded { budget_bytes, .. }) if budget_bytes == 2 * 1024 * 1024
    ), "cumulative decoded layers must fail inside build_psd_from_clip");
}

#[test]
fn f3_damaged_declared_mask_and_mipmap_reported_not_clean() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.add_raster(10, 64, 64, &[Some(compress_rgba_tile([90, 120, 150, 255]))], false, false);
    let bad_mask_key = b"exta_bad_mask".to_vec();
    b.mipmaps.push((20, 20));
    b.mipmap_infos.push((20, 20));
    b.offscreens.push((20, bad_mask_key.clone(), make_offscreen_attr(64, 64, 1, 1, false, 1, 0, false)));
    b.extas.push((bad_mask_key, b"corrupt-block-stream".to_vec()));

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let mut missing_mask = TestLayer::base(2, "Missing Mask Exta");
    missing_mask.render_mipmap = 10;
    missing_mask.mask_mipmap = 999;
    missing_mask.visibility = 3;
    missing_mask.next = 3;

    let mut bad_mask = TestLayer::base(3, "Corrupt Mask Exta");
    bad_mask.render_mipmap = 10;
    bad_mask.mask_mipmap = 20;
    bad_mask.visibility = 3;
    bad_mask.next = 4;

    let mut broken_paint = TestLayer::base(4, "Broken Paint Mipmap");
    broken_paint.render_mipmap = 888;

    b.layers = vec![root, missing_mask, bad_mask, broken_paint];
    let outcome = import_psd_bytes(&b.build(), "damaged_refs.clip", &limits, &cancel).unwrap();

    assert!(outcome.report.items_in(ReportGroup::NotImported).any(|i| {
        i.kind == ReportKind::DamagedMaskSkipped && i.layer_name.as_deref() == Some("Missing Mask Exta")
    }));
    assert!(outcome.report.items_in(ReportGroup::NotImported).any(|i| {
        i.kind == ReportKind::DamagedMaskSkipped && i.layer_name.as_deref() == Some("Corrupt Mask Exta")
    }));
    assert!(outcome.report.items_in(ReportGroup::NotImported).any(|i| {
        i.kind == ReportKind::DamagedLayerSkipped && i.layer_name.as_deref() == Some("Broken Paint Mipmap")
    }));
    assert!(outcome.document.has_import_notes());
}

#[test]
fn f4_sparse_white_default_fill_omitted_tile_is_opaque_white() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits::default();
    let mut b = ClipBuilder::new(768, 256, 72.0);
    b.add_raster(
        10,
        768,
        256,
        &[Some(compress_rgba_tile([10, 20, 30, 255])), None, Some(compress_rgba_tile([40, 50, 60, 255]))],
        false,
        true,
    );
    b.add_raster(
        11,
        768,
        256,
        &[None, Some(compress_rgba_tile([70, 80, 90, 255])), None],
        false,
        true,
    );
    b.add_raster(12, 768, 256, &[None, None, None], false, true);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut l_mid_gap = TestLayer::base(2, "Sparse White");
    l_mid_gap.render_mipmap = 10;
    l_mid_gap.next = 3;
    let mut l_edges = TestLayer::base(3, "White Edges");
    l_edges.render_mipmap = 11;
    l_edges.next = 4;
    let mut l_all_empty = TestLayer::base(4, "White Paper");
    l_all_empty.render_mipmap = 12;
    b.layers = vec![root, l_mid_gap, l_edges, l_all_empty];

    let outcome = import_psd_bytes(&b.build(), "sparse_white.clip", &limits, &cancel).unwrap();
    let find_occ = |name: &str| {
        outcome
            .document
            .artwork
            .occurrences
            .iter()
            .find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o))
            .unwrap()
    };
    let occ = find_occ("Sparse White");
    assert_eq!(sample_paint_rgba(&outcome.document, occ, 10, 10), [10, 20, 30, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, occ, 300, 10), [255, 255, 255, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, occ, 520, 10), [40, 50, 60, 255]);

    let edges = find_occ("White Edges");
    assert_eq!(sample_paint_rgba(&outcome.document, edges, 10, 10), [255, 255, 255, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, edges, 300, 10), [70, 80, 90, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, edges, 600, 10), [255, 255, 255, 255]);

    let paper = find_occ("White Paper");
    assert_eq!(sample_paint_rgba(&outcome.document, paper, 10, 10), [255, 255, 255, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, paper, 600, 10), [255, 255, 255, 255]);
}

#[test]
fn gray_and_single_plane_raster_layers_open_with_their_pixels() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(256, 256, 72.0);
    let gray_tile: Vec<u8> = std::iter::repeat_n(255u8, 256 * 256).chain(std::iter::repeat_n(90u8, 256 * 256)).collect();
    b.add_packed(10, 256, 256, &[Some(zip_compress(&gray_tile))], 1, false, false);
    b.add_packed(11, 256, 256, &[Some(compress_mask_tile(128))], 0, false, false);
    b.add_packed(12, 256, 256, &[Some(compress_mask_tile(128))], 0, false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut gray = TestLayer::base(2, "Gray");
    gray.render_mipmap = 10;
    gray.next = 3;
    let mut ink = TestLayer::base(3, "Ink");
    ink.render_mipmap = 11;
    ink.color_reduction = Some([1, 1, 0]);
    ink.next = 4;
    let mut both = TestLayer::base(4, "Black and white");
    both.render_mipmap = 12;
    both.color_reduction = Some([1, 1, 1]);
    b.layers = vec![root, gray, ink, both];

    let outcome = import_psd_bytes(&b.build(), "gray.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let occurrence = |name: &str| outcome.document.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o));
    assert_eq!(sample_paint_rgba(&outcome.document, occurrence("Gray").unwrap(), 10, 10), [90, 90, 90, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, occurrence("Ink").unwrap(), 10, 10), [0, 0, 0, 128]);
    assert!(occurrence("Black and white").is_none());
    let unsupported: Vec<_> = outcome.report.items.iter().filter(|i| i.kind == ReportKind::UnsupportedLayerPixels).map(|i| i.layer_name.as_deref()).collect();
    assert_eq!(unsupported, [Some("Black and white")]);
}

#[test]
fn one_bit_monochrome_layers_and_masks_open_with_their_pixels() {
    let cancel = AtomicBool::new(false);
    let mut planes = vec![0u8; 2 * 8192];
    planes[0] = 0b1010_0001;
    planes[32] = 0b0100_0000;
    planes[8192] = 0b0010_0000;
    let mut mask_plane = vec![0u8; 8192];
    mask_plane[0] = 0b1000_0000;
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_packed(10, 256, 256, &[Some(zip_compress(&planes))], 1, false, true);
    b.add_packed(11, 256, 256, &[Some(zip_compress(&mask_plane))], 0, false, true);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut lines = TestLayer::base(2, "Lines");
    lines.render_mipmap = 10;
    lines.next = 3;
    let mut masked = TestLayer::base(3, "Masked");
    masked.render_mipmap = 12;
    masked.mask_mipmap = 11;
    b.layers = vec![root, lines, masked];

    let outcome = import_psd_bytes(&b.build(), "mono.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let occurrence = |name: &str| outcome.document.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
    let lines = occurrence("Lines");
    let alpha = |x, y| sample_paint_rgba(&outcome.document, lines, x, y)[3];
    assert_eq!(sample_paint_rgba(&outcome.document, lines, 0, 0), [0, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, lines, 2, 0), [255, 255, 255, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, lines, 7, 0), [0, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, lines, 1, 1), [0, 0, 0, 255]);
    assert_eq!([alpha(1, 0), alpha(6, 0), alpha(8, 0), alpha(0, 1)], [0; 4]);
    let masked = occurrence("Masked");
    assert_eq!(sample_mask_u8(&outcome.document, masked, 0, 0), 255);
    assert_eq!(sample_mask_u8(&outcome.document, masked, 1, 0), 0);
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
}

#[test]
fn a_layer_color_recolors_the_layer_and_only_paper_becomes_a_fill() {
    let cancel = AtomicBool::new(false);
    let mut planes = vec![0u8; 2 * 8192];
    planes[0] = 0b1100_0000;
    planes[8192] = 0b0100_0000;
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_packed(10, 256, 256, &[Some(zip_compress(&planes))], 1, false, true);
    b.add_raster(11, 256, 256, &[Some(compress_rgba_tile([0, 0, 0, 255]))], false, false);
    let channel = |v: i64| v * i64::from(u32::MAX) / 255;
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut notes = TestLayer::base(2, "Notes");
    notes.render_mipmap = 10;
    notes.draw_color_enable = 1;
    notes.draw_color_rgb = [channel(0), channel(102), channel(255)];
    notes.draw_color_sub_rgb = [channel(255), channel(204), channel(0)];
    notes.next = 3;
    let mut paper = TestLayer::base(3, "Paper");
    paper.render_mipmap = 11;
    paper.draw_color_enable = 1;
    paper.draw_color_rgb = [channel(250), channel(240), channel(230)];
    paper.paper_fill = true;
    b.layers = vec![root, notes, paper];

    let outcome = import_psd_bytes(&b.build(), "notes.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let occurrence = |name: &str| outcome.document.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
    let notes = occurrence("Notes");
    assert_eq!(sample_paint_rgba(&outcome.document, notes, 0, 0), [0, 102, 255, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, notes, 1, 0), [255, 204, 0, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, notes, 2, 0)[3], 0);
    let paper = occurrence("Paper");
    let OccurrenceContent::Effect(fill) = paper.content else { panic!("paper is not a fill") };
    assert_eq!(outcome.document.artwork.effects.get(fill).unwrap().program.id.as_ref(), "solid_color");
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
}

#[test]
fn a_comic_frame_folder_keeps_its_frame_line_above_its_masked_panel() {
    let cancel = AtomicBool::new(false);
    let mut frame_planes = vec![0u8; 2 * 8192];
    frame_planes[0] = 0xff;
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_packed(20, 256, 256, &[Some(zip_compress(&frame_planes))], 1, false, true);
    b.add_raster(11, 256, 256, &[Some(compress_mask_tile(0))], true, false);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut panel = TestLayer::base(2, "Panel");
    panel.folder = 1;
    panel.first_child = 3;
    panel.mask_mipmap = 11;
    panel.frame_mipmap = 20;
    panel.next = 4;
    let mut art = TestLayer::base(3, "Art");
    art.render_mipmap = 12;
    let mut broken = TestLayer::base(4, "Broken Panel");
    broken.folder = 1;
    broken.frame_mipmap = 999;
    b.layers = vec![root, panel, art, broken];

    let outcome = import_psd_bytes(&b.build(), "page.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    let names: Vec<_> = root.entries.iter().map(|&h| {
        let occ = doc.artwork.occurrences.get(h).unwrap();
        (occ.name.to_string(), matches!(occ.content, OccurrenceContent::Stack(_)))
    }).collect();
    assert_eq!(names, [("Broken Panel".into(), true), ("Panel".into(), false), ("Panel".into(), true)]);
    let frame = doc.artwork.occurrences.get(root.entries[1]).unwrap();
    assert!(frame.visible && frame.mask.is_none());
    assert_eq!(sample_paint_rgba(doc, frame, 7, 0), [0, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(doc, frame, 8, 0)[3], 0);
    let panel = doc.artwork.occurrences.get(root.entries[2]).unwrap();
    assert_eq!(sample_mask_u8(doc, panel, 7, 0), 0);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::FrameAsPixels, Some("Panel")), (ReportKind::FrameWithoutPixels, Some("Broken Panel"))]);
}

#[test]
fn a_lost_frame_line_keeps_its_panel_as_the_base_of_clipped_layers_above() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    b.add_raster(13, 256, 256, &[Some(compress_rgba_tile([200, 100, 50, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut panel = TestLayer::base(2, "Panel");
    panel.folder = 1;
    panel.first_child = 3;
    panel.frame_mipmap = 999;
    panel.next = 4;
    let mut art = TestLayer::base(3, "Art");
    art.render_mipmap = 12;
    let mut shade = TestLayer::base(4, "Shade");
    shade.render_mipmap = 13;
    shade.clip = 1;
    b.layers = vec![root, panel, art, shade];

    let outcome = import_psd_bytes(&b.build(), "page.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    let entries: Vec<_> = root.entries.iter().map(|&h| doc.artwork.occurrences.get(h).unwrap()).collect();
    assert_eq!(entries.iter().map(|occ| occ.name.to_string()).collect::<Vec<_>>(), ["Shade", "Panel"]);
    assert_eq!((entries[0].attachment, entries[0].visible), (Attachment::Clip, true));
    let panel_id = doc.artwork.occurrences.iter().find_map(|(h, id, _)| (h == root.entries[1]).then_some(id)).unwrap();
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref(), i.occurrence_id)).collect();
    assert_eq!(items, [(ReportKind::FrameWithoutPixels, Some("Panel"), Some(panel_id))]);
}

#[test]
fn a_flattened_panel_without_its_frame_line_keeps_its_clipped_layers_off_the_layer_below() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    b.add_raster(13, 256, 256, &[Some(compress_rgba_tile([200, 100, 50, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut scene = TestLayer::base(2, "Scene");
    scene.folder = 1;
    scene.first_child = 3;
    let mut landscape = TestLayer::base(3, "Landscape");
    landscape.render_mipmap = 12;
    landscape.next = 4;
    let mut panel = TestLayer::base(4, "Panel");
    panel.folder = 1;
    panel.frame_mipmap = 999;
    panel.next = 5;
    let mut shade = TestLayer::base(5, "Shade");
    shade.render_mipmap = 13;
    shade.clip = 1;
    b.layers = vec![root, scene, landscape, panel, shade];
    let bytes = b.build();

    for (max_nesting_depth, flattened) in [(6, false), (5, true)] {
        let limits = PsdImportLimits { max_nesting_depth, ..PsdImportLimits::default() };
        let outcome = import_psd_bytes(&bytes, "page.clip", &limits, &cancel).unwrap();
        let doc = &outcome.document;
        let handle = |name: &str| doc.artwork.occurrences.iter().find_map(|(h, _, occ)| (occ.name.as_ref() == name).then_some(h));
        let shade = doc.artwork.occurrences.get(handle("Shade").unwrap()).unwrap();
        let mut items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.clone().unwrap_or_default(), i.occurrence_id.is_some())).collect();
        items.sort_by(|a, b| a.1.cmp(&b.1));
        if flattened {
            assert_eq!(handle("Panel"), None);
            assert_eq!((shade.attachment, shade.visible), (Attachment::None, false));
            assert_eq!(items, [
                (ReportKind::DeepGroupFlattened, "Panel".into(), false),
                (ReportKind::FrameWithoutPixels, "Panel".into(), false),
                (ReportKind::ClippingDropped, "Shade".into(), true),
            ]);
        } else {
            assert_eq!((shade.attachment, shade.visible), (Attachment::Clip, true));
            assert_eq!(doc.clipping_base(handle("Shade").unwrap()), handle("Panel"));
            assert_eq!(items, [(ReportKind::FrameWithoutPixels, "Panel".into(), true)]);
        }
    }
}

#[test]
fn a_mask_that_cant_be_read_keeps_the_layer_or_folder_paint_and_its_clipped_layers() {
    let cancel = AtomicBool::new(false);
    for (corrupt, visibility, folder) in [(false, 1, false), (false, 3, false), (true, 3, false), (false, 3, true), (true, 1, true)] {
        let label = format!("corrupt {corrupt}, visibility {visibility}, folder {folder}");
        let mut b = ClipBuilder::new(256, 256, 72.0);
        b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
        b.add_raster(13, 256, 256, &[Some(compress_rgba_tile([200, 100, 50, 255]))], false, false);
        if corrupt {
            b.add_raster(14, 256, 256, &[Some(zip_compress(&[255]))], true, false);
        } else {
            b.add_packed(14, 256, 256, &[Some(compress_mask_tile(255))], 1, false, false);
        }
        let mut root = TestLayer::base(1, "Root");
        root.folder = 1;
        root.first_child = 2;
        let mut base = TestLayer::base(2, "Base");
        base.mask_mipmap = 14;
        base.visibility = visibility;
        base.next = 3;
        let mut paint = TestLayer::base(4, "Paint");
        paint.render_mipmap = 12;
        if folder {
            base.folder = 1;
            base.first_child = 4;
        } else {
            base.render_mipmap = 12;
        }
        let mut shade = TestLayer::base(3, "Shade");
        shade.render_mipmap = 13;
        shade.clip = 1;
        b.layers = if folder { vec![root, base, shade, paint] } else { vec![root, base, shade] };

        let outcome = import_psd_bytes(&b.build(), "masked.clip", &PsdImportLimits::default(), &cancel).unwrap();
        let doc = &outcome.document;
        let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
        let entries: Vec<_> = root.entries.iter().map(|&h| doc.artwork.occurrences.get(h).unwrap()).collect();
        assert_eq!(entries.iter().map(|occ| occ.name.to_string()).collect::<Vec<_>>(), ["Shade", "Base"], "{label}");
        assert_eq!((entries[0].attachment, entries[0].visible), (Attachment::Clip, true), "{label}");
        assert!(entries[1].visible && entries[1].mask.is_none(), "{label}");
        let painted = match entries[1].content {
            OccurrenceContent::Stack(stack) => doc.artwork.occurrences.get(doc.artwork.stacks.get(stack).unwrap().entries[0]).unwrap(),
            _ => entries[1],
        };
        assert_eq!(sample_paint_rgba(doc, painted, 3, 3), [10, 20, 30, 255], "{label}");
        let base_id = doc.artwork.occurrences.id(root.entries[1]);
        let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref(), i.occurrence_id)).collect();
        assert_eq!(items, [(ReportKind::DamagedMaskSkipped, Some("Base"), base_id)], "{label}");
    }
}

#[test]
fn a_mask_that_cant_be_read_gives_back_the_memory_its_rows_held() {
    let cancel = AtomicBool::new(false);
    let clip = |ramp: bool| {
        let mut b = ClipBuilder::new(512, 512, 72.0);
        let solid = Some(compress_rgba_tile([10, 20, 30, 255]));
        b.add_raster(12, 512, 512, &[solid.clone(), solid.clone(), solid.clone(), solid], false, false);
        let rows: Vec<u8> = (0..256 * 256).map(|i| if ramp { (i % 256) as u8 } else { 255 }).collect();
        b.add_raster(14, 256, 512, &[Some(zip_compress(&rows)), Some(zip_compress(&[255]))], true, false);
        let mut root = TestLayer::base(1, "Root");
        root.folder = 1;
        root.first_child = 2;
        let mut base = TestLayer::base(2, "Base");
        base.render_mipmap = 12;
        base.mask_mipmap = 14;
        base.next = 3;
        let mut top = TestLayer::base(3, "Top");
        top.render_mipmap = 12;
        b.layers = vec![root, base, top];
        b.build()
    };
    let opens = |clip: &Vec<u8>, budget: u64| {
        let mut limits = PsdImportLimits::default();
        limits.project.raster_bytes = budget;
        let index = scan_source(clip, limits.max_file_bytes, &cancel).unwrap();
        build_psd_from_clip(clip, &index, &limits, &cancel).is_ok()
    };
    let (flat, ramp) = (clip(false), clip(true));
    let (mut refused, mut enough) = (0u64, 64 << 20);
    while refused + 1 < enough {
        let budget = (refused + enough) / 2;
        if opens(&flat, budget) { enough = budget } else { refused = budget }
    }
    assert!(opens(&ramp, enough), "a {enough}-byte budget opens the flat mask but not the ramp");
}

#[test]
fn folders_nested_past_the_depth_limit_keep_their_deepest_layer() {
    let cancel = AtomicBool::new(false);
    let limits = PsdImportLimits { max_nesting_depth: 16, ..PsdImportLimits::default() };
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_raster(12, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    b.add_raster(13, 256, 256, &[Some(compress_rgba_tile([40, 50, 60, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    b.layers.push(root);
    for id in 2..=21 {
        let mut folder = TestLayer::base(id, "Folder");
        folder.folder = 1;
        folder.first_child = if id == 21 { 300 } else { id + 1 };
        folder.next = if id == 2 { 400 } else { 0 };
        b.layers.push(folder);
    }
    let mut deep = TestLayer::base(300, "Deep");
    deep.render_mipmap = 12;
    let mut outside = TestLayer::base(400, "Outside");
    outside.render_mipmap = 13;
    b.layers.extend([deep, outside]);

    let outcome = import_psd_bytes(&b.build(), "nested.clip", &limits, &cancel).unwrap();
    assert!(outcome.report.items.iter().any(|i| i.kind == ReportKind::DeepGroupFlattened));
    let doc = &outcome.document;
    let entries = |stack| doc.artwork.stacks.get(stack).unwrap().entries.iter().map(|&h| doc.artwork.occurrences.get(h).unwrap()).collect::<Vec<_>>();
    let root_entries = entries(doc.composition().result);
    assert_eq!(root_entries.iter().map(|occ| occ.name.to_string()).collect::<Vec<_>>(), ["Outside", "Folder"]);
    assert_eq!(sample_paint_rgba(doc, root_entries[0], 0, 0), [40, 50, 60, 255]);
    let mut stack = doc.composition().result;
    while let Some(inner) = entries(stack).iter().find_map(|occ| match occ.content {
        OccurrenceContent::Stack(inner) => Some(inner),
        _ => None,
    }) {
        stack = inner;
    }
    let deepest = entries(stack);
    assert_eq!(deepest.iter().map(|occ| occ.name.to_string()).collect::<Vec<_>>(), ["Deep"]);
    assert_eq!(sample_paint_rgba(doc, deepest[0], 0, 0), [10, 20, 30, 255]);
}

#[test]
fn vector_text_and_3d_layers_without_a_saved_render_are_not_called_damaged() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false)));
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut strokes = TestLayer::base(2, "Strokes");
    strokes.render_mipmap = 30;
    strokes.next = 3;
    b.vector_layer_ids.push(2);
    let mut caption = TestLayer::base(3, "Caption");
    caption.render_mipmap = 30;
    caption.has_text = true;
    caption.next = 4;
    let mut pose = TestLayer::base(4, "Pose");
    pose.render_mipmap = 30;
    pose.pose_3d = true;
    pose.next = 5;
    let mut paint = TestLayer::base(5, "Paint");
    paint.render_mipmap = 30;
    b.layers = vec![root, strokes, caption, pose, paint];

    let outcome = import_psd_bytes(&b.build(), "uncached.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [
        (ReportKind::VectorWithoutPixels, Some("Strokes")),
        (ReportKind::TextWithoutPixels, Some("Caption")),
        (ReportKind::ThreeDWithoutPixels, Some("Pose")),
        (ReportKind::DamagedLayerSkipped, Some("Paint")),
    ]);
}

type VectorPoint = ([f64; 2], f32, f32, Option<[f64; 2]>);

fn vector_object(header_len: u32, styles: &[u32], radius: f64, rgb: [u8; 3], flags: u32, points: &[VectorPoint]) -> Vec<u8> {
    let stride = if points.iter().any(|p| p.3.is_some()) { 104 } else { 88 };
    let mut out = Vec::new();
    for word in [header_len, 76, stride, 88, points.len() as u32, flags, 0, 0, 0, 0] { out.extend(word.to_be_bytes()); }
    for channel in rgb.into_iter().chain([255; 3]) { out.extend((u32::from(channel) << 24).to_be_bytes()); }
    out.extend(1.0f64.to_be_bytes());
    for style in styles { out.extend(style.to_be_bytes()); }
    out.extend(radius.to_be_bytes());
    out.extend(0u32.to_be_bytes());
    assert_eq!(out.len(), header_len as usize);
    for &([x, y], pressure, width, control) in points {
        let start = out.len();
        out.extend(x.to_be_bytes());
        out.extend(y.to_be_bytes());
        out.extend([0; 20]);
        out.extend(pressure.to_be_bytes());
        out.extend([0; 16]);
        out.extend(width.to_be_bytes());
        out.resize(start + 88, 0);
        for value in control.into_iter().flatten() { out.extend(value.to_be_bytes()); }
        out.resize(start + stride as usize, 0);
    }
    out
}

#[test]
fn vector_lines_without_a_saved_render_open_as_editable_strokes() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false)));
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut ink = TestLayer::base(2, "Ink");
    ink.render_mipmap = 30;
    ink.offset_x = -10;
    ink.offset_y = 5;
    ink.next = 3;
    let mut pencil = TestLayer::base(3, "Pencil");
    pencil.render_mipmap = 30;
    pencil.next = 4;
    let mut curve = TestLayer::base(4, "Curve");
    curve.render_mipmap = 30;
    curve.next = 5;
    let mut balloon = TestLayer::base(5, "Balloon");
    balloon.render_mipmap = 30;
    b.layers = vec![root, ink, pencil, curve, balloon];
    let line = [([20.0, 10.0], 0.5, 1.0, None), ([30.0, 20.0], 1.0, 0.5, None), ([40.0, 10.0], 0.5, 1.0, None)];
    let arc = [([0.0, 0.0], 1.0, 1.0, Some([12.0, 24.0])), ([24.0, 0.0], 1.0, 1.0, Some([0.0; 2]))];
    let objects = [
        (2, vector_object(92, &[0, 7], 3.0, [200, 20, 40], 0x2081, &line)),
        (3, vector_object(88, &[8], 2.0, [0, 0, 0], 0x81, &line[..1])),
        (4, vector_object(88, &[0], 1.0, [0, 0, 0], 0x21, &arc)),
        (5, vector_object(96, &[0, 7, 0], 2.0, [0, 0, 0], 0x81, &line)),
    ];
    let mut rows = Vec::new();
    for (main_id, (layer_id, payload)) in (1..).zip(objects) {
        let key = format!("extrnlid{layer_id:032}").into_bytes();
        b.extas.push((key.clone(), payload));
        rows.push(vec![SqlValue::Int(main_id), SqlValue::Int(layer_id), SqlValue::Blob(key)]);
    }
    b.tables.push(("VectorObjectList", "CREATE TABLE VectorObjectList(MainId INTEGER, LayerId INTEGER, VectorData BLOB)", rows));
    let pressure_effector = [0x11u32, 0, 5].iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<_>>();
    b.tables.push(("BrushStyle", "CREATE TABLE BrushStyle(MainId INTEGER, SizeEffector BLOB, PatternStyle INTEGER)", vec![
        vec![SqlValue::Int(7), SqlValue::Blob(pressure_effector), SqlValue::Int(0)],
        vec![SqlValue::Int(8), SqlValue::Blob(0x01u32.to_be_bytes().to_vec()), SqlValue::Int(3)],
    ]));
    let graph = [0.0f64, 0.0, 0.5, 0.0, 1.0, 1.0].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<_>>();
    b.tables.push(("BrushEffectorGraphData", "CREATE TABLE BrushEffectorGraphData(MainId INTEGER, ControlNumber INTEGER, ControlPoints BLOB)", vec![
        vec![SqlValue::Int(5), SqlValue::Int(3), SqlValue::Blob(graph)],
    ]));

    let outcome = import_psd_bytes(&b.build(), "vectors.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::VectorBrushSimplified, Some("Pencil")), (ReportKind::VectorWithoutPixels, Some("Balloon"))]);
    let artwork = &outcome.document.artwork;
    let vector_of = |name: &str| {
        let occ = artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
        let OccurrenceContent::Vector(handle) = occ.content else { panic!("{name} is not a vector layer") };
        artwork.vectors.get(handle).unwrap().clone()
    };

    let ink = vector_of("Ink");
    let (_, item) = ink.paths().next().unwrap();
    let anchors = item.geometry.subpaths()[0].to_vec();
    assert_eq!(anchors.iter().map(|a| a.point()).collect::<Vec<_>>(), [[10.0, 15.0], [20.0, 25.0], [30.0, 15.0]]);
    assert_eq!(anchors[1].out_handle(), [snap(0.7 * 20.0 / 3.0), 0.0]);
    let stroke = item.style.strokes().next().unwrap();
    assert_eq!((stroke.width, stroke.cap), (6.0, Cap::Round));
    assert_eq!(stroke.paint.rgb().unwrap().rgba, [200.0 / 255.0, 20.0 / 255.0, 40.0 / 255.0, 1.0]);
    let profile = stroke.profile.as_ref().unwrap();
    assert_eq!([profile.at(0, 0.0), profile.at(1, 0.0), profile.at(1, 1.0)], [[0.25; 2], [0.5; 2], [0.25; 2]]);

    let pencil = vector_of("Pencil");
    let (_, dot) = pencil.paths().next().unwrap();
    assert_eq!(dot.geometry.subpaths()[0].to_vec().iter().map(|a| a.point()).collect::<Vec<_>>(), [[20.0, 10.0]]);
    let stroke = dot.style.strokes().next().unwrap();
    assert_eq!((stroke.width, stroke.profile.is_none()), (4.0, true));

    let curve = vector_of("Curve");
    let (_, arc) = curve.paths().next().unwrap();
    let anchors = arc.geometry.subpaths()[0].to_vec();
    assert_eq!([anchors[0].out_handle(), anchors[1].in_handle()], [[8.0, 16.0], [-8.0, 16.0]]);
}

#[test]
fn vector_lines_close_only_when_their_closed_flag_is_set() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false)));
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut open = TestLayer::base(2, "Open");
    open.render_mipmap = 30;
    open.next = 3;
    let mut closed = TestLayer::base(3, "Closed");
    closed.render_mipmap = 30;
    b.layers = vec![root, open, closed];
    let points = [([10.0, 40.0], 1.0, 1.0, None), ([32.0, 10.0], 1.0, 1.0, None), ([54.0, 40.0], 1.0, 1.0, None)];
    let mut rows = Vec::new();
    for (main_id, (layer_id, flags)) in (1..).zip([(2, 0x1081), (3, 0x181)]) {
        let key = format!("extrnlid{layer_id:032}").into_bytes();
        b.extas.push((key.clone(), vector_object(88, &[0], 1.0, [0, 0, 0], flags, &points)));
        rows.push(vec![SqlValue::Int(main_id), SqlValue::Int(layer_id), SqlValue::Blob(key)]);
    }
    b.tables.push(("VectorObjectList", "CREATE TABLE VectorObjectList(MainId INTEGER, LayerId INTEGER, VectorData BLOB)", rows));

    let outcome = import_psd_bytes(&b.build(), "closed.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let artwork = &outcome.document.artwork;
    let closed_of = |name: &str| {
        let occ = artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
        let OccurrenceContent::Vector(handle) = occ.content else { panic!("{name} is not a vector layer") };
        let vector = artwork.vectors.get(handle).unwrap();
        vector.paths().next().unwrap().1.geometry.subpaths()[0].closed
    };
    assert_eq!([closed_of("Open"), closed_of("Closed")], [false, true]);
}

#[test]
fn gradient_fills_without_a_saved_render_draw_from_their_stops() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false)));
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut short = TestLayer::base(2, "Short header");
    short.render_mipmap = 30;
    short.gradation_info = Some(make_gradation_blob(
        None,
        16,
        &[([0, 0, 0], u32::MAX, 0, false), ([255, 255, 255], 0, 32768, false)],
        Some((0, 0, 0.0, 0.0, 64.0, 0.0)),
    ));
    short.next = 3;
    let mut long = TestLayer::base(3, "Long header");
    long.render_mipmap = 30;
    long.gradation_info = Some(make_gradation_blob(
        None,
        24,
        &[([237, 194, 148], u32::MAX, 0, false), ([149, 123, 95], u32::MAX, 32768, false)],
        Some((0, 0, 0.0, 0.0, 0.0, 64.0)),
    ));
    b.layers = vec![root, short, long];

    let outcome = import_psd_bytes(&b.build(), "gradients.clip", &PsdImportLimits::default(), &cancel).unwrap();
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
    for (name, first, last) in [("Short header", [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 0.0]), ("Long header", [237.0 / 255.0, 194.0 / 255.0, 148.0 / 255.0, 1.0], [149.0 / 255.0, 123.0 / 255.0, 95.0 / 255.0, 1.0])] {
        let fill = effect_layer(&outcome, name);
        assert_eq!(fill.program.id.as_ref(), "gradient_fill");
        let EffectValue::Gradient(ref gradient) = *effect_param(fill, "gradient") else { panic!("expected gradient") };
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);
        assert!(close(gradient.stops[0].color.rgba, first), "{name}: {:?}", gradient.stops[0]);
        assert!(close(gradient.stops.last().unwrap().color.rgba, last), "{name}: {:?}", gradient.stops.last());
    }
}

#[test]
fn clip_gradient_maps_become_gradient_map_filters_with_linear_stops() {
    let stops = gradient_stop_data(16, &[([14, 0, 40], u32::MAX, 0, true), ([89, 36, 102], u32::MAX, 0x5A00, false), ([145, 75, 123], u32::MAX, 0x7F80, false)]);
    let mut payload = (stops.len() as u32).to_be_bytes().to_vec();
    payload.extend_from_slice(&stops);
    let outcome = import_clip_filter(make_filter_blob(9, &payload));
    let map = effect_layer(&outcome, "Correction");
    assert_eq!(map.program.id.as_ref(), "gradient_map");
    let EffectValue::Gradient(ref gradient) = *effect_param(map, "gradient") else { panic!("expected gradient") };
    let stops: Vec<_> = gradient.stops.iter().map(|s| (s.position, s.color.rgba.map(|c| (c * 255.0).round() as u8))).collect();
    assert_eq!(stops, [(0.0, [14, 0, 40, 255]), (0.703125, [89, 36, 102, 255]), (0.99609375, [145, 75, 123, 255]), (1.0, [145, 75, 123, 255])]);
    let kinds: Vec<_> = outcome.report.items.iter().map(|i| i.kind.clone()).collect();
    assert_eq!(kinds, [ReportKind::CloseMatchGradientMap]);

    let truncated = import_clip_filter(make_filter_blob(9, &payload[..payload.len() - 8]));
    let kinds: Vec<_> = truncated.report.items.iter().map(|i| i.kind.clone()).collect();
    assert_eq!(kinds, [ReportKind::UnsupportedAdjustment { key: "grdm".into() }]);
}

#[test]
fn a_missing_render_uses_the_original_raster_in_place_and_lists_transformed_ones() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false)));
    b.add_raster(31, 64, 64, &[Some(compress_rgba_tile([200, 40, 60, 255]))], false, false);
    b.add_raster(32, 32, 32, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut blush = TestLayer::base(2, "Blush");
    blush.render_mipmap = 30;
    blush.timeline_mipmap = 31;
    blush.next = 3;
    let mut moved = TestLayer::base(3, "Moved");
    moved.render_mipmap = 30;
    moved.timeline_mipmap = 31;
    moved.timeline_offset_x = 5;
    moved.next = 4;
    let mut heart = TestLayer::base(4, "Heart");
    heart.render_mipmap = 30;
    heart.resizable_mipmap = 32;
    b.layers = vec![root, blush, moved, heart];

    let outcome = import_psd_bytes(&b.build(), "originals.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let blush = outcome.document.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == "Blush").then_some(o)).unwrap();
    assert_eq!(sample_paint_rgba(&outcome.document, blush, 10, 10), [200, 40, 60, 255]);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::TransformedWithoutPixels, Some("Moved")), (ReportKind::TransformedWithoutPixels, Some("Heart"))]);
}

fn resizable_image_info_quad(size: (u32, u32), quad: [f64; 8], repeat: (u32, u32, u32)) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [120, 16, 4, 0, repeat.0, repeat.1, 2, 2, size.0, size.1] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for v in [1.0f64, 1.0, 0.0, 0.0, 0.0, f64::from(size.0) / 2.0, f64::from(size.1) / 2.0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for v in [3u32, 1, 0, 1, 0, repeat.2] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for v in quad {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

fn resizable_image_info(size: (u32, u32), scale: f64, origin: (f64, f64), repeat: bool) -> Vec<u8> {
    let tile = u32::from(repeat);
    let (w, h) = (f64::from(size.0) * scale, f64::from(size.1) * scale);
    resizable_image_info_quad(
        size,
        [origin.0, origin.1, origin.0 + w, origin.1, origin.0, origin.1 + h, origin.0 + w, origin.1 + h],
        (tile, 3 * tile, tile),
    )
}

fn resizable_image_info_perspective(size: (u32, u32)) -> Vec<u8> {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    resizable_image_info_quad(size, [0.0, 0.0, w, 0.0, 0.0, h, w + 12.0, h - 4.0], (0, 0, 0))
}

#[test]
fn resizable_originals_are_placed_with_their_saved_offset_scale_and_repeat() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(128, 128, 72.0);
    b.mipmaps.push((30, 30));
    b.mipmap_infos.push((30, 30));
    b.offscreens.push((30, b"exta_never_saved".to_vec(), make_offscreen_attr(128, 128, 1, 1, false, 1, 4, false)));
    b.add_raster(32, 300, 300, &[Some(compress_rgba_tile([10, 20, 30, 255])), None, None, None], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut placed = TestLayer::base(2, "Placed");
    placed.render_mipmap = 30;
    placed.resizable_mipmap = 32;
    placed.resizable_info = Some(resizable_image_info((300, 300), 1.0, (8.0, 4.0), false));
    placed.next = 3;
    let mut tiled = TestLayer::base(3, "Tiled");
    tiled.render_mipmap = 30;
    tiled.resizable_mipmap = 32;
    tiled.resizable_info = Some(resizable_image_info((300, 300), 0.25, (0.0, 0.0), true));
    tiled.next = 4;
    let mut scaled = TestLayer::base(4, "Scaled");
    scaled.render_mipmap = 30;
    scaled.resizable_mipmap = 32;
    scaled.resizable_info = Some(resizable_image_info((300, 300), 0.5, (20.0, 30.0), false));
    scaled.next = 5;
    let mut perspective = TestLayer::base(5, "Perspective");
    perspective.render_mipmap = 30;
    perspective.resizable_mipmap = 32;
    perspective.resizable_info = Some(resizable_image_info_perspective((300, 300)));
    b.layers = vec![root, placed, tiled, scaled, perspective];

    let outcome = import_psd_bytes(&b.build(), "placed.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
    let (color, clear) = ([10, 20, 30, 255], [0, 0, 0, 0]);
    assert_eq!([(7, 4), (8, 4), (8, 3), (100, 100)].map(|(x, y)| sample_paint_rgba(doc, layer("Placed"), x, y)), [clear, color, clear, color]);
    assert_eq!([(10, 10), (70, 10), (80, 10), (10, 70), (10, 80), (120, 120)].map(|(x, y)| sample_paint_rgba(doc, layer("Tiled"), x, y)), [color, clear, color, clear, color, color]);
    assert_eq!([(19, 31), (20, 30), (20, 29), (147, 157), (148, 157)].map(|(x, y)| sample_paint_rgba(doc, layer("Scaled"), x, y)), [clear, color, clear, color, clear]);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::TransformedWithoutPixels, Some("Perspective"))]);
}

#[test]
fn a_render_with_only_empty_tiles_draws_the_painted_original() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.add_raster(30, 64, 64, &[None], false, false);
    b.add_raster(31, 64, 64, &[Some(compress_rgba_tile([200, 40, 60, 255]))], false, false);
    b.add_raster(32, 32, 32, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut floor = TestLayer::base(2, "Floor");
    floor.render_mipmap = 30;
    floor.timeline_mipmap = 31;
    floor.next = 3;
    let mut figure = TestLayer::base(3, "Figure");
    figure.render_mipmap = 30;
    figure.resizable_mipmap = 32;
    figure.resizable_info = Some(resizable_image_info((32, 32), 1.0, (8.0, 4.0), false));
    figure.next = 4;
    let mut rug = TestLayer::base(4, "Rug");
    rug.render_mipmap = 30;
    rug.resizable_mipmap = 32;
    rug.resizable_info = Some(resizable_image_info_perspective((32, 32)));
    b.layers = vec![root, floor, figure, rug];

    let outcome = import_psd_bytes(&b.build(), "empty_render.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
    let (color, clear) = ([10, 20, 30, 255], [0, 0, 0, 0]);
    assert_eq!(sample_paint_rgba(doc, layer("Floor"), 10, 10), [200, 40, 60, 255]);
    assert_eq!([(7, 4), (8, 4), (39, 35), (40, 36)].map(|(x, y)| sample_paint_rgba(doc, layer("Figure"), x, y)), [clear, color, color, clear]);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::TransformedWithoutPixels, Some("Rug"))]);
}

#[test]
fn a_layer_with_an_empty_render_and_no_painted_original_stays_empty_and_unlisted() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.add_raster(30, 64, 64, &[None], false, false);
    b.add_raster(31, 64, 64, &[None], false, false);
    b.add_raster(32, 32, 32, &[None], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut blank = TestLayer::base(2, "Blank");
    blank.render_mipmap = 30;
    blank.timeline_mipmap = 31;
    blank.next = 3;
    let mut blank_placed = TestLayer::base(3, "Blank Placed");
    blank_placed.render_mipmap = 30;
    blank_placed.resizable_mipmap = 32;
    blank_placed.resizable_info = Some(resizable_image_info((32, 32), 1.0, (8.0, 4.0), false));
    blank_placed.next = 4;
    let mut bare = TestLayer::base(4, "Bare");
    bare.render_mipmap = 30;
    b.layers = vec![root, blank, blank_placed, bare];

    let outcome = import_psd_bytes(&b.build(), "empty_layers.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();
    assert_eq!(["Blank", "Blank Placed", "Bare"].map(|name| sample_paint_rgba(doc, layer(name), 10, 10)), [[0, 0, 0, 0]; 3]);
    assert!(outcome.report.items.is_empty());
}

#[test]
fn a_transformed_layer_without_pixels_keeps_its_mask_and_is_listed_and_one_without_a_mask_is_left_out() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.add_raster(30, 64, 64, &[None], false, false);
    b.add_raster(32, 32, 32, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    b.add_raster(33, 64, 64, &[Some(compress_mask_tile(128))], true, true);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut rug = TestLayer::base(2, "Rug");
    rug.render_mipmap = 30;
    rug.resizable_mipmap = 32;
    rug.resizable_info = Some(resizable_image_info_perspective((32, 32)));
    rug.next = 3;
    let mut swirl = TestLayer::base(3, "Swirl");
    swirl.render_mipmap = 30;
    swirl.resizable_mipmap = 32;
    swirl.resizable_info = rug.resizable_info.clone();
    swirl.mask_mipmap = 33;
    swirl.opacity = 128;
    swirl.visibility = 0;
    b.layers = vec![root, rug, swirl];

    let outcome = import_psd_bytes(&b.build(), "transformed.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, id, o)| (o.name.as_ref() == name).then_some((id, o)));
    assert!(layer("Rug").is_none());
    let (swirl_id, swirl) = layer("Swirl").expect("the masked layer is kept");
    assert_eq!(sample_paint_rgba(doc, swirl, 10, 10), [0, 0, 0, 0]);
    assert_eq!(sample_mask_u8(doc, swirl, 10, 10), 128);
    assert!((swirl.opacity - 0.5).abs() < 0.01 && !swirl.visible);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref(), i.occurrence_id)).collect();
    assert_eq!(items, [(ReportKind::TransformedWithoutPixels, Some("Rug"), None), (ReportKind::TransformedWithoutPixels, Some("Swirl"), Some(swirl_id))]);
}

#[test]
fn a_layer_with_unreadable_pixels_is_listed_and_the_rest_of_the_file_opens() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.add_packed(10, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], 4, false, false);
    b.add_packed(11, 256, 256, &[Some(compress_mask_tile(200))], 2, false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut sketch = TestLayer::base(2, "Sketch");
    sketch.render_mipmap = 10;
    sketch.next = 3;
    let mut screentone = TestLayer::base(3, "Screentone");
    screentone.render_mipmap = 11;
    b.layers = vec![root, sketch, screentone];

    let outcome = import_psd_bytes(&b.build(), "tone.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let names: Vec<_> = outcome.document.artwork.occurrences.iter().map(|(_, _, o)| o.name.to_string()).collect();
    assert_eq!(names, ["Sketch"]);
    let sketch = outcome.document.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == "Sketch").then_some(o)).unwrap();
    assert_eq!(sample_paint_rgba(&outcome.document, sketch, 10, 10), [10, 20, 30, 255]);
    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [(ReportKind::UnsupportedLayerPixels, Some("Screentone"))]);
    assert_eq!(ReportKind::UnsupportedLayerPixels.group(), ReportGroup::NotImported);
}

#[test]
fn animation_folders_show_the_saved_cel_from_either_track_layout_and_keep_unreadable_ones_as_authored() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    b.layers.push(root);
    let folders = [("Walk", "aa-01", ["A", "B"]), ("Blink", "bb-02", ["Open", "Closed"]), ("Pause", "cc-03", ["Still", "Moving"]), ("Wave", "dd-04", ["Up", "Down"])];
    for (i, (name, uuid, cels)) in folders.into_iter().enumerate() {
        let id = 2 + 3 * i as i64;
        let mut folder = TestLayer::base(id, name);
        folder.folder = 1;
        folder.first_child = id + 1;
        folder.next = if i + 1 < folders.len() { id + 3 } else { 0 };
        folder.animation_uuid = Some(uuid);
        let mut first = TestLayer::base(id + 1, cels[0]);
        first.next = id + 2;
        b.layers.extend([folder, first, TestLayer::base(id + 2, cels[1])]);
    }
    let tracks: [([u8; 2], MixerLayout, &[CelClip<'_>]); 3] = [
        ([0xaa, 0x01], MixerLayout::Offsets, &[([0.0, 6.0, 0.0], &[(0.0, "A")]), ([6.0, 60.0, 0.0], &[(0.0, "B"), (6.0, "A")])]),
        ([0xbb, 0x02], MixerLayout::Sequential, &[([0.0, 60.0, 0.0], &[(0.0, "Open"), (8.0, "Closed")])]),
        ([0xcc, 0x03], MixerLayout::Sequential, &[([0.0, 6.0, 0.0], &[(0.0, "Still")])]),
    ];
    let mut rows = Vec::new();
    for (i, (uuid, layout, clips)) in tracks.into_iter().enumerate() {
        let key = format!("extrnlid{i:032}").into_bytes();
        b.extas.push((key.clone(), cel_track_mixer(layout, clips)));
        let (old, new) = match layout { MixerLayout::Sequential => (SqlValue::Blob(key), SqlValue::Null), MixerLayout::Offsets => (SqlValue::Null, SqlValue::Blob(key)) };
        rows.push(vec![SqlValue::Int(i as i64 + 1), SqlValue::Int(2000), SqlValue::Blob(uuid.to_vec()), old, new]);
    }
    b.tables.push(("TimeLine", "CREATE TABLE TimeLine(MainId INTEGER, FrameRate REAL, CurrentFrame REAL)", vec![vec![SqlValue::Int(1), SqlValue::Real(24.0), SqlValue::Real(4.0)]]));
    b.tables.push(("Track", "CREATE TABLE Track(MainId INTEGER, TrackKind INTEGER, LayerUuidWithTrack BLOB, TrackActionMixer BLOB, TrackActionMixer2 BLOB)", rows));

    let outcome = import_psd_bytes(&b.build(), "walk.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let visible: HashMap<_, _> = outcome.document.artwork.occurrences.iter().map(|(_, _, o)| (o.name.to_string(), o.visible)).collect();
    let cels = ["A", "B", "Open", "Closed", "Still", "Moving", "Up", "Down"];
    assert_eq!(cels.map(|cel| visible[cel]), [false, true, false, true, false, false, true, true]);
    assert!(outcome.report.items.is_empty());
    assert_eq!(outcome.report.extras.timeline, 1);
}

#[test]
fn f5_mid_run_cancellation_aborts_source_sqlite_overflow_exta_and_preview() {
    struct CancelAfterReads {
        data: Vec<u8>,
        reads: AtomicUsize,
        cancel_after: usize,
        cancel: Arc<AtomicBool>,
    }
    impl ReadAt for CancelAfterReads {
        fn len(&self) -> u64 { self.data.len() as u64 }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> {
            let n = self.reads.fetch_add(1, Ordering::Relaxed) + 1;
            if n >= self.cancel_after {
                self.cancel.store(true, Ordering::Relaxed);
            }
            self.data.as_slice().read_at(offset, buf)
        }
    }

    let mut b = ClipBuilder::new(256, 256, 72.0);
    b.preview_png = Some(make_png_rgba(128, 128, [20, 40, 60, 255]));
    b.add_raster(10, 256, 256, &[Some(compress_rgba_tile([10, 20, 30, 255]))], false, false);
    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;
    let mut l = TestLayer::base(2, "Paint");
    l.render_mipmap = 10;
    b.layers = vec![root, l];
    let clip_bytes = b.build();

    let cancel = Arc::new(AtomicBool::new(false));
    let src = Source::new(Arc::new(CancelAfterReads {
        data: clip_bytes,
        reads: AtomicUsize::new(0),
        cancel_after: 3,
        cancel: Arc::clone(&cancel),
    }));
    assert!(matches!(
        crate::import_psd_source(src, "mid_cancel.clip", &PsdImportLimits::default(), &cancel),
        Err(PsdImportError::Cancelled)
    ));

    let mut exta_data_polls = 0usize;
    let many_blocks: Vec<Option<Vec<u8>>> = (0..200).map(|_| None).collect();
    let stream = make_block_stream(&many_blocks, false);
    assert!(matches!(
        parse_exta_blocks_with(&stream, &mut || {
            exta_data_polls += 1;
            exta_data_polls >= 2
        }),
        Err(PsdImportError::Cancelled)
    ));
    assert_eq!(exta_data_polls, 2);

    let mut status_stream = make_block_stream(&[None], false);
    for _ in 0..200 {
        put_utf16be(&mut status_stream, "BlockStatus");
        status_stream.extend_from_slice(&0u32.to_be_bytes());
        status_stream.extend_from_slice(&0u32.to_be_bytes());
        status_stream.extend_from_slice(&0u32.to_be_bytes());
    }
    let mut exta_status_polls = 0usize;
    assert!(matches!(
        parse_exta_blocks_with(&status_stream, &mut || {
            exta_status_polls += 1;
            exta_status_polls >= 2
        }),
        Err(PsdImportError::Cancelled)
    ));
    assert_eq!(exta_status_polls, 2);

    let opaque_preview = vec![255u8; 256 * 256 * 4];
    let mut alpha_polls = 0usize;
    let alpha_res = preview_rgba_to_planes_with(256, 256, opaque_preview, 256, 256, &mut ClipAdmission::new(0), &mut || {
        alpha_polls += 1;
        alpha_polls == 3
    });
    assert!(
        matches!(alpha_res, Err(PsdImportError::Cancelled)),
        "preview alpha scan must cancel mid-scan before plane allocation, got {alpha_res:?}"
    );
    assert_eq!(alpha_polls, 3);

    let small_blob = vec![0xABu8; 16_384 * 10];
    let small_over_db = test_database(&[("Canvas", "CREATE TABLE Canvas(B BLOB)", vec![vec![SqlValue::Blob(small_blob)]])]);
    let small_db = open(&small_over_db).unwrap();
    let mut base_polls = 0usize;
    assert!(small_db.table_limited_with("Canvas", SqliteLimits::with_budget(8 << 20), &mut || {
        base_polls += 1;
        false
    }).unwrap().is_some());

    let huge_blob = vec![0xABu8; 16_384 * 140];
    let over_db = test_database(&[("Canvas", "CREATE TABLE Canvas(B BLOB)", vec![vec![SqlValue::Blob(huge_blob)]])]);
    let db = open(&over_db).unwrap();
    let mut sql_polls = 0usize;
    assert_eq!(
        db.table_limited_with("Canvas", SqliteLimits::with_budget(16 << 20), &mut || {
            sql_polls += 1;
            sql_polls > base_polls
        }),
        Err(SqliteReadError::Cancelled)
    );
    assert_eq!(sql_polls, base_polls + 1);
}

#[test]
fn clip_limits_budget_cancellation_and_bad_tiles() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    let mut r = TestLayer::base(1, "Root");
    r.folder = 1;
    r.first_child = 2;
    let mut l1 = TestLayer::base(2, "L1");
    l1.next = 3;
    let l2 = TestLayer::base(3, "L2");
    b.layers = vec![r, l1, l2];
    let bytes = b.build();

    let mut dim_limits = PsdImportLimits::default();
    dim_limits.project.dimension = 32;
    assert!(matches!(
        import_psd_bytes(&bytes, "dim.clip", &dim_limits, &cancel),
        Err(PsdImportError::UnsupportedDimension { width: 64, height: 64, max: 32 })
    ));

    let mut layer_limits = PsdImportLimits::default();
    layer_limits.project.layers = 1;
    assert!(matches!(
        import_psd_bytes(&bytes, "layers.clip", &layer_limits, &cancel),
        Err(PsdImportError::UnsupportedLayerCount { max: 1, .. })
    ));

    let budget_limits = PsdImportLimits { max_file_bytes: 128, ..Default::default() };
    assert!(matches!(
        import_psd_bytes(&bytes, "budget.clip", &budget_limits, &cancel),
        Err(PsdImportError::MemoryLimitExceeded { .. })
    ));

    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(matches!(
        import_psd_bytes(&bytes, "cancel.clip", &PsdImportLimits::default(), &cancel),
        Err(PsdImportError::Cancelled)
    ));
    assert!(matches!(
        import_psd_flattened_image(&bytes, &PsdImportLimits::default(), &cancel),
        Err(PsdImportError::Cancelled)
    ));
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);

    let mut trunc_tile = ClipBuilder::new(64, 64, 72.0);
    trunc_tile.add_raster(10, 64, 64, &[Some(zip_compress(&[1u8; 32]))], false, false);
    let mut tr = TestLayer::base(1, "Root");
    tr.folder = 1;
    tr.first_child = 2;
    let mut tl = TestLayer::base(2, "Trunc");
    tl.render_mipmap = 10;
    trunc_tile.layers = vec![tr, tl];
    assert!(matches!(
        import_psd_bytes(&trunc_tile.build(), "trunc_tile.clip", &PsdImportLimits::default(), &cancel),
        Err(PsdImportError::Parse(_))
    ));

    let mut bit_packed = ClipBuilder::new(64, 64, 72.0);
    let attr = make_offscreen_attr(64, 64, 1, 1, false, 1, 0, true);
    let key = b"exta_bit".to_vec();
    bit_packed.mipmaps.push((10, 10));
    bit_packed.mipmap_infos.push((10, 10));
    bit_packed.offscreens.push((10, key.clone(), attr));
    bit_packed.extas.push((key, make_block_stream(&[Some(compress_mask_tile(255))], true)));
    let mut br = TestLayer::base(1, "Root");
    br.folder = 1;
    br.first_child = 2;
    let mut bl = TestLayer::base(2, "Mono");
    bl.render_mipmap = 10;
    bit_packed.layers = vec![br, bl];
    let mono = import_psd_bytes(&bit_packed.build(), "mono.clip", &PsdImportLimits::default(), &cancel).unwrap();
    assert!(mono.report.items.iter().any(|i| i.kind == ReportKind::UnsupportedLayerPixels && i.layer_name.as_deref() == Some("Mono")));
}

#[test]
fn material_attributes_with_fourteen_parameter_words_are_read() {
    let mut attr = make_offscreen_attr(1000, 1000, 4, 4, false, 1, 0, false);
    attr[4..8].copy_from_slice(&94u32.to_be_bytes());
    let params_end = 16 + 22 + 16 + 64;
    attr.drain(params_end - 8..params_end);
    let parsed = parse_offscreen_attribute(&attr).unwrap();
    assert_eq!((parsed.width, parsed.height, parsed.grid_w, parsed.grid_h), (1000, 1000, 4, 4));
    assert!(matches!(packing(&parsed, false, true), Some(Packing::Ink)));
}

#[test]
fn tiles_that_leave_part_of_the_image_uncovered_are_refused() {
    let tile = zip_compress(&vec![255u8; 2 * 256 * 256]);
    let attr = parse_offscreen_attribute(&make_offscreen_attr(300, 200, 1, 1, false, 1, 1, false)).unwrap();
    let decoded = decode_clip_tiles(&attr, &[Some(tile.as_slice())], Packing::Gray, &AtomicBool::new(false), |_, _, _, _, _| {});
    assert!(decoded.is_err());
}

fn tone_effect_blob_full(
    shape: u32,
    density_source: u32,
    density: u32,
    lines_per_inch: f64,
    angle: i32,
    position: (i32, i32),
    posterized: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    put_utf16be(&mut out, "EffectTone");
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&600f64.to_be_bytes());
    for v in [shape, density_source, density] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&lines_per_inch.to_be_bytes());
    for v in [1, 0, angle as u32, 30, 0, position.0 as u32, position.1 as u32, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    if posterized {
        put_utf16be(&mut out, "EffectTonePosterize");
        out.extend_from_slice(&28u32.to_be_bytes());
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(&[0; 24]);
    }
    out
}

#[test]
fn screentones_import_as_live_screentone_filters_and_unsupported_ones_are_listed() {
    use layer_core::{
        EffectValue, LayerBlend,
        authored::{Affine64, OccurrenceContent},
    };
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(256, 256, 600.0);
    let gray_tile = |gray: u8| -> Vec<u8> { std::iter::repeat_n(255u8, 256 * 256).chain(std::iter::repeat_n(gray, 256 * 256)).collect() };
    for (id, gray) in [(10, 179), (11, 0), (12, 179), (13, 179), (14, 179), (16, 128), (17, 179), (18, 179), (19, 179)] {
        b.add_packed(id, 256, 256, &[Some(zip_compress(&gray_tile(gray)))], 1, false, false);
    }
    b.add_packed(15, 256, 256, &[Some(zip_compress(&(0..256 * 256).map(|i| if i % 256 < 128 { 0 } else { 255 }).collect::<Vec<u8>>()))], 0, false, false);

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let mut gray = TestLayer::base(2, "Gray");
    gray.render_mipmap = 10;
    gray.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));
    gray.next = 3;

    let mut faint = TestLayer::base(3, "Faint black");
    faint.render_mipmap = 11;
    faint.opacity = 77;
    faint.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));
    faint.next = 4;

    let mut noise = TestLayer::base(4, "Noise");
    noise.render_mipmap = 12;
    noise.effect_info = Some(tone_effect_blob_full(7, 1, 20, 60.0, 45, (0, 0), false));
    noise.next = 5;

    let mut lines = TestLayer::base(5, "Lines");
    lines.render_mipmap = 13;
    lines.effect_info = Some(tone_effect_blob_full(4, 0, 20, 50.0, 37, (0, 0), false));
    lines.next = 6;

    let mut shifted = TestLayer::base(6, "Shifted");
    shifted.render_mipmap = 14;
    shifted.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (8, -3), false));
    shifted.next = 7;

    let mut fill = TestLayer::base(7, "Tone fill");
    fill.gradation_info = Some(make_gradation_blob(Some([10, 200, 30]), 16, &[], None));
    fill.mask_mipmap = 15;
    fill.effect_info = Some(tone_effect_blob_full(1, 2, 30, 60.0, 45, (0, 0), false));
    fill.next = 8;

    let mut folder = TestLayer::base(8, "Tone folder");
    folder.folder = 17;
    folder.first_child = 9;
    folder.composite = 30;
    folder.opacity = 128;
    folder.draw_color_enable = 1;
    folder.draw_color_rgb = [u32::MAX as i64, 0, 0];
    folder.draw_color_sub_rgb = [0, 0, u32::MAX as i64];
    folder.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));
    folder.next = 10;

    let mut child = TestLayer::base(9, "Child gray");
    child.render_mipmap = 16;

    let mut square = TestLayer::base(10, "Square shape");
    square.render_mipmap = 17;
    square.effect_info = Some(tone_effect_blob_full(2, 0, 20, 60.0, 45, (0, 0), false));
    square.next = 11;

    let mut posterized = TestLayer::base(11, "Posterized");
    posterized.render_mipmap = 18;
    posterized.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), true));
    posterized.next = 12;

    let mut grad = TestLayer::base(12, "Tone gradient");
    grad.gradation_info = Some(make_gradation_blob(
        None,
        16,
        &[([0, 0, 0], u32::MAX, 0, false), ([255, 255, 255], u32::MAX, 32768, false)],
        Some((0, 0, 0.0, 0.0, 256.0, 0.0)),
    ));
    grad.opacity = 128;
    grad.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));
    grad.next = 13;

    let mut text = TestLayer::base(13, "Tone text");
    text.render_mipmap = 19;
    text.has_text = true;
    text.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));
    text.next = 14;

    let mut hidden_tone = TestLayer::base(14, "Hidden tone");
    hidden_tone.render_mipmap = 10;
    hidden_tone.visibility = 0;
    hidden_tone.effect_info = Some(tone_effect_blob_full(1, 0, 20, 60.0, 45, (0, 0), false));

    b.layers = vec![root, gray, faint, noise, lines, shifted, fill, folder, child, square, posterized, grad, text, hidden_tone];

    let outcome = import_psd_bytes(&b.build(), "tone.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let scene = outcome.document.scene();
    let find = |name: &str| {
        outcome.document.artwork.occurrences.iter().find_map(|(h, _, o)| (o.name.as_ref() == name).then_some((h, o))).unwrap()
    };
    let attached_screentone = |owner| {
        let attached = scene.attached_effects(owner);
        assert_eq!(attached.len(), 1);
        assert_eq!(scene.occurrence(attached[0]).unwrap().name.as_ref(), "Screentone");
        let app = scene.effect_application(attached[0]).unwrap();
        assert_eq!(app.program.id.as_ref(), "screentone");
        (app, layer_core::EffectView::new(&app.program, &app.values))
    };

    let (gray_h, gray_occ) = find("Gray");
    assert_eq!(gray_occ.opacity, 1.0);
    assert_eq!(sample_paint_rgba(&outcome.document, gray_occ, 30, 30), [179, 179, 179, 255]);
    let (_, gray_fx) = attached_screentone(gray_h);
    assert_eq!(gray_fx.choice("shape"), Some("dots"));
    assert_eq!(gray_fx.value("size"), Some(&EffectValue::Number(10.0)));
    assert_eq!(gray_fx.value("angle"), Some(&EffectValue::Number(45.0)));
    assert_eq!(gray_fx.value("density"), Some(&EffectValue::Number(100.0)));
    assert_eq!(gray_fx.value("clear_paper"), Some(&EffectValue::Toggle(false)));

    let (faint_h, faint_occ) = find("Faint black");
    assert_eq!(faint_occ.opacity, 1.0);
    let (_, faint_fx) = attached_screentone(faint_h);
    let Some(EffectValue::Number(dens)) = faint_fx.value("density") else { panic!() };
    assert!((*dens - (77.0 / 256.0) * 100.0).abs() < 1e-4);

    let (noise_h, _) = find("Noise");
    let (_, noise_fx) = attached_screentone(noise_h);
    assert_eq!(noise_fx.choice("shape"), Some("noise"));
    assert_eq!(noise_fx.value("clear_paper"), Some(&EffectValue::Toggle(true)));

    let (lines_h, _) = find("Lines");
    let (_, lines_fx) = attached_screentone(lines_h);
    assert_eq!(lines_fx.choice("shape"), Some("lines"));
    assert_eq!(lines_fx.value("size"), Some(&EffectValue::Number(12.0)));
    assert_eq!(lines_fx.value("angle"), Some(&EffectValue::Number(37.0)));

    let (shifted_h, _) = find("Shifted");
    let (shifted_app, _) = attached_screentone(shifted_h);
    assert_eq!(shifted_app.spatial.unwrap().mapping, Affine64([1.0, 0.0, 0.0, 1.0, 8.0, -3.0]));

    let find_stack = |name: &str| {
        outcome.document.artwork.occurrences.iter().find_map(|(h, _, o)| {
            (o.name.as_ref() == name && matches!(o.content, OccurrenceContent::Stack(_))).then_some((h, o))
        }).unwrap()
    };

    let (fill_h, fill_occ) = find_stack("Tone fill");
    let OccurrenceContent::Stack(fill_stack) = fill_occ.content else { unreachable!() };
    let (_, fill_fx) = attached_screentone(fill_h);
    assert_eq!(fill_fx.value("clear_paper"), Some(&EffectValue::Toggle(true)));
    let inner_fill = outcome.document.artwork.stacks.get(fill_stack).unwrap().entries[0];
    let inner_occ = outcome.document.artwork.occurrences.get(inner_fill).unwrap();
    let OccurrenceContent::Effect(solid_h) = inner_occ.content else { panic!() };
    let solid = outcome.document.artwork.effects.get(solid_h).unwrap();
    let Some(EffectValue::Color(fill_color)) = layer_core::EffectView::new(&solid.program, &solid.values).value("color") else { panic!() };
    assert!((fill_color.rgba[0] - 0.7).abs() < 1e-4);
    assert_eq!([sample_mask_u8(&outcome.document, inner_occ, 10, 10), sample_mask_u8(&outcome.document, inner_occ, 200, 10)], [0, 255]);

    let (folder_h, folder_occ) = find("Tone folder");
    assert_eq!(folder_occ.blend, LayerBlend::Normal);
    assert_eq!(folder_occ.opacity, 1.0);
    let (_, folder_fx) = attached_screentone(folder_h);
    assert_eq!(folder_fx.value("density"), Some(&EffectValue::Number(50.0)));
    let Some(EffectValue::Color(ink)) = folder_fx.value("ink") else { panic!() };
    let Some(EffectValue::Color(paper)) = folder_fx.value("paper") else { panic!() };
    assert!((ink.rgba[0] - 1.0).abs() < 1e-4 && ink.rgba[1].abs() < 1e-4 && ink.rgba[2].abs() < 1e-4);
    assert!(paper.rgba[0].abs() < 1e-4 && paper.rgba[1].abs() < 1e-4 && (paper.rgba[2] - 1.0).abs() < 1e-4);

    let (grad_h, _) = find_stack("Tone gradient");
    let (_, grad_fx) = attached_screentone(grad_h);
    assert_eq!(grad_fx.value("density"), Some(&EffectValue::Number(50.0)));

    let (text_h, _) = find("Tone text");
    let (_, text_fx) = attached_screentone(text_h);
    assert_eq!(text_fx.choice("shape"), Some("dots"));

    for name in ["Square shape", "Posterized"] {
        let (h, occ) = find(name);
        assert!(scene.attached_effects(h).is_empty(), "{name}");
        assert_eq!(sample_paint_rgba(&outcome.document, occ, 30, 30), [179, 179, 179, 255], "{name}");
    }

    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [
        (ReportKind::FillBaseGrouped, Some("Tone fill")),
        (ReportKind::ToneEffect, Some("Square shape")),
        (ReportKind::ToneEffect, Some("Posterized")),
        (ReportKind::FillBaseGrouped, Some("Tone gradient")),
        (ReportKind::TextAsPixels, Some("Tone text")),
    ]);

    let (hidden_h, _) = find("Hidden tone");
    let hidden_fx = scene.attached_effects(hidden_h)[0];
    assert!(!scene.visible(hidden_h) && !scene.visible(hidden_fx));
    let mut shown = outcome.document.artwork.occurrences.get(hidden_h).unwrap().clone();
    shown.visible = true;
    let mut editor = layer_core::Editor::new(outcome.document.clone());
    editor.perform(layer_core::Edit::Occurrence(
        layer_core::RecordChange::replace(&editor.document().artwork.occurrences, hidden_h, Some(shown)).unwrap(),
    )).unwrap();
    let shown_scene = editor.document().scene();
    assert!(shown_scene.visible(hidden_h) && shown_scene.visible(hidden_fx));
}

#[test]
fn resizable_affine_rotation_flip_skew_repeat_and_antialiased_edges() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(128, 128, 72.0);
    b.add_raster(30, 128, 128, &[None], false, false);
    let quad_tile = compress_rgba_tile_fn(|x, y| {
        if x >= 32 || y >= 32 {
            return [0, 0, 0, 0];
        }
        match (x < 16, y < 16) {
            (true, true) => [240, 20, 20, 255],
            (false, true) => [20, 240, 20, 255],
            (true, false) => [20, 20, 240, 255],
            (false, false) => [240, 240, 20, 255],
        }
    });
    let red_tile = compress_rgba_tile_fn(|x, y| if x < 32 && y < 32 { [255, 0, 0, 255] } else { [0, 0, 0, 0] });
    b.add_raster(32, 32, 32, &[Some(quad_tile)], false, false);
    b.add_raster(33, 32, 32, &[Some(red_tile)], false, false);

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let mut rot90 = TestLayer::base(2, "Rot90");
    rot90.render_mipmap = 30;
    rot90.resizable_mipmap = 32;
    rot90.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [42.0, 10.0, 42.0, 42.0, 10.0, 10.0, 10.0, 42.0],
        (0, 0, 0),
    ));
    rot90.next = 3;

    let mut flipped = TestLayer::base(3, "Flipped");
    flipped.render_mipmap = 30;
    flipped.resizable_mipmap = 32;
    flipped.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [42.0, 10.0, 10.0, 10.0, 42.0, 42.0, 10.0, 42.0],
        (0, 0, 0),
    ));
    flipped.next = 4;

    let mut skewed = TestLayer::base(4, "Skewed");
    skewed.render_mipmap = 30;
    skewed.resizable_mipmap = 32;
    skewed.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [10.0, 10.0, 42.0, 10.0, 26.0, 42.0, 58.0, 42.0],
        (0, 0, 0),
    ));
    skewed.next = 5;

    let mut rep0 = TestLayer::base(5, "Repeat130");
    rep0.render_mipmap = 30;
    rep0.resizable_mipmap = 32;
    rep0.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [0.0, 0.0, 32.0, 0.0, 0.0, 32.0, 32.0, 32.0],
        (1, 3, 0),
    ));
    rep0.next = 6;

    let mut rep1 = TestLayer::base(6, "Repeat131");
    rep1.render_mipmap = 30;
    rep1.resizable_mipmap = 32;
    rep1.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [0.0, 0.0, 32.0, 0.0, 0.0, 32.0, 32.0, 32.0],
        (1, 3, 1),
    ));
    rep1.next = 7;

    let angle = 30.0f64.to_radians();
    let (ca, sa) = (angle.cos() * 32.0, angle.sin() * 32.0);
    let mut aa_rot = TestLayer::base(7, "AaRot");
    aa_rot.render_mipmap = 30;
    aa_rot.resizable_mipmap = 33;
    aa_rot.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [40.0, 20.0, 40.0 + ca, 20.0 + sa, 40.0 - sa, 20.0 + ca, 40.0 + ca - sa, 20.0 + sa + ca],
        (0, 0, 0),
    ));
    aa_rot.next = 8;

    let mut old112 = TestLayer::base(8, "Header112");
    old112.render_mipmap = 30;
    old112.resizable_mipmap = 32;
    let mut blob112 = vec![0u8; 176];
    blob112[..4].copy_from_slice(&112u32.to_be_bytes());
    old112.resizable_info = Some(blob112);
    old112.next = 9;

    let mut collinear = TestLayer::base(9, "Collinear");
    collinear.render_mipmap = 30;
    collinear.resizable_mipmap = 32;
    collinear.resizable_info = Some(resizable_image_info_quad(
        (32, 32),
        [0.0, 0.0, 32.0, 0.0, 32.0, 0.0, 64.0, 0.0],
        (0, 0, 0),
    ));

    b.layers = vec![root, rot90, flipped, skewed, rep0, rep1, aa_rot, old112, collinear];
    let outcome = import_psd_bytes(&b.build(), "affine.clip", &PsdImportLimits::default(), &cancel).unwrap();
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();

    let (red, green, blue, yellow) = ([240, 20, 20, 255], [20, 240, 20, 255], [20, 20, 240, 255], [240, 240, 20, 255]);
    assert_eq!(
        [(34, 18), (34, 34), (18, 18), (18, 34)].map(|(x, y)| sample_paint_rgba(doc, layer("Rot90"), x, y)),
        [red, green, blue, yellow]
    );
    assert_eq!(
        [(34, 18), (18, 18), (34, 34), (18, 34)].map(|(x, y)| sample_paint_rgba(doc, layer("Flipped"), x, y)),
        [red, green, blue, yellow]
    );
    assert_eq!(sample_paint_rgba(doc, layer("Skewed"), 22, 18), red);
    assert_eq!(sample_paint_rgba(doc, layer("Skewed"), 48, 34), yellow);
    assert_eq!(sample_paint_rgba(doc, layer("Skewed"), 12, 38), [0, 0, 0, 0]);

    for (x, y) in [(8, 8), (40, 8), (8, 40), (72, 72), (104, 104)] {
        assert_eq!(sample_paint_rgba(doc, layer("Repeat130"), x, y), red, "rep0 ({x},{y})");
        assert_eq!(sample_paint_rgba(doc, layer("Repeat131"), x, y), red, "rep1 ({x},{y})");
    }
    for (x, y) in [(24, 8), (56, 40), (88, 72)] {
        assert_eq!(sample_paint_rgba(doc, layer("Repeat130"), x, y), green, "rep0 green ({x},{y})");
        assert_eq!(sample_paint_rgba(doc, layer("Repeat131"), x, y), green, "rep1 green ({x},{y})");
    }

    let mut partial_edges = 0usize;
    let mut solid_interior = 0usize;
    for y in 15..75 {
        for x in 15..75 {
            let px = sample_paint_rgba(doc, layer("AaRot"), x, y);
            if px[3] == 255 {
                assert_eq!(px, [255, 0, 0, 255]);
                solid_interior += 1;
            } else if px[3] > 0 {
                assert_eq!([px[0], px[1], px[2]], [255, 0, 0], "premultiplied edge halo at ({x},{y}): {px:?}");
                partial_edges += 1;
            }
        }
    }
    assert!(solid_interior > 700 && partial_edges > 40, "interior={solid_interior} edges={partial_edges}");

    let items: Vec<_> = outcome.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.as_deref())).collect();
    assert_eq!(items, [
        (ReportKind::TransformedWithoutPixels, Some("Header112")),
        (ReportKind::TransformedWithoutPixels, Some("Collinear")),
    ]);
}

#[test]
fn resizable_extreme_shrink_repeat_has_no_shimmer_or_seams_and_honors_limits() {
    let cancel = AtomicBool::new(false);
    let mut b = ClipBuilder::new(64, 64, 72.0);
    b.add_raster(30, 64, 64, &[None], false, false);

    let stripe_tile = compress_rgba_tile_fn(|x, _| if (x / 4) % 2 == 0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] });
    b.add_raster(32, 1024, 1024, &vec![Some(stripe_tile); 16], false, false);

    let red_tile = compress_rgba_tile([240, 20, 20, 255]);
    let blue_tile = compress_rgba_tile([20, 20, 240, 255]);
    let half_tiles: Vec<Option<Vec<u8>>> = (0..16)
        .map(|i| Some(if i % 4 < 2 { red_tile.clone() } else { blue_tile.clone() }))
        .collect();
    b.add_raster(33, 1024, 1024, &half_tiles, false, false);

    let mut root = TestLayer::base(1, "Root");
    root.folder = 1;
    root.first_child = 2;

    let ang = 90.46f64.to_radians();
    let (u_dx, u_dy) = (ang.cos() * 3.85, ang.sin() * 3.85);
    let (v_dx, v_dy) = (-ang.sin() * 4.56, ang.cos() * 4.56);
    let mut stripe = TestLayer::base(2, "MicroStripe");
    stripe.render_mipmap = 30;
    stripe.resizable_mipmap = 32;
    stripe.resizable_info = Some(resizable_image_info_quad(
        (1024, 1024),
        [10.0, 10.0, 10.0 + u_dx, 10.0 + u_dy, 10.0 + v_dx, 10.0 + v_dy, 10.0 + u_dx + v_dx, 10.0 + u_dy + v_dy],
        (1, 3, 0),
    ));
    stripe.next = 3;

    let mut bands = TestLayer::base(3, "RepeatBands");
    bands.render_mipmap = 30;
    bands.resizable_mipmap = 33;
    bands.resizable_info = Some(resizable_image_info_quad(
        (1024, 1024),
        [0.0, 0.0, 8.0, 0.0, 0.0, 8.0, 8.0, 8.0],
        (1, 3, 0),
    ));

    b.layers = vec![root, stripe, bands];
    let bytes = b.build();

    let outcome = import_psd_bytes(&bytes, "micro.clip", &PsdImportLimits::default(), &cancel).unwrap();
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
    let doc = &outcome.document;
    let layer = |name: &str| doc.artwork.occurrences.iter().find_map(|(_, _, o)| (o.name.as_ref() == name).then_some(o)).unwrap();

    for y in 0..64 {
        for x in 0..64 {
            let px = sample_paint_rgba(doc, layer("MicroStripe"), x, y);
            assert_eq!(px[3], 255);
            assert!((120..=136).contains(&px[0]) && px[0] == px[1] && px[1] == px[2], "shimmer at ({x},{y}): {px:?}");
        }
    }

    for y in 0..56 {
        for x in 0..56 {
            let p0 = sample_paint_rgba(doc, layer("RepeatBands"), x, y);
            let px = sample_paint_rgba(doc, layer("RepeatBands"), x + 8, y);
            let py = sample_paint_rgba(doc, layer("RepeatBands"), x, y + 8);
            assert_eq!(p0, px, "horizontal repeat seam at ({x},{y}): {p0:?} vs {px:?}");
            assert_eq!(p0, py, "vertical repeat seam at ({x},{y}): {p0:?} vs {py:?}");
        }
    }
    assert_eq!(sample_paint_rgba(doc, layer("RepeatBands"), 1, 1), [240, 20, 20, 255]);
    assert_eq!(sample_paint_rgba(doc, layer("RepeatBands"), 5, 1), [20, 20, 240, 255]);

    assert!(matches!(
        import_psd_bytes(&bytes, "micro.clip", &PsdImportLimits::default(), &AtomicBool::new(true)),
        Err(PsdImportError::Cancelled)
    ));
    let tight = PsdImportLimits { max_file_bytes: 2 * 1024 * 1024, ..PsdImportLimits::default() };
    assert!(matches!(
        import_psd_bytes(&bytes, "micro.clip", &tight, &cancel),
        Err(PsdImportError::MemoryLimitExceeded { .. })
    ));
}
