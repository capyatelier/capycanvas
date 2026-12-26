use crate::{
    clip::{
        container::{BinReader, ClipIndex, parse_exta_blocks, read_source_bounded},
        strokes::{self, ClipBrush, ClipStrokes},
        tiles::{ClipAdmission, DecodedClipBitmap, LayerColor, decode_clip_bitmap, packing, parse_offscreen_attribute},
        tone::{Tone, ToneSpec, read_tone},
    },
    error::PsdImportError,
    limits::{PsdImportLimits, check_cancelled, effective_memory_budget, preflight_header, try_alloc_zeroed},
    report::SavedComposite,
    sqlite::{Database, SqliteLimits, SqliteReadError, Table, Value},
};
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::{
    BlendSpace, LayerBlend,
    raster::TILE_SIZE,
    color::{
        ColorProfile, DocumentColor, RgbSpace, SampleDepth,
        source::{SourceBuilder, SourceChannels, SourceInterpretation},
    },
};
use psd_format::{
    BlendMode, BlendingRanges, ChannelData, ColorMode, Compression, Descriptor, Header, ImageData,
    ImageResource, LayerFlags, LayerInfo, LayerInfoPlacement, LayerMask, LayerRecord, MaskData,
    PsdError, PsdFile, ReadAt, Rect, ResolutionInfo, SectionType, TaggedBlock, Version,
    VersionedDescriptor,
    compression::{PlaneLayout, decode_planes_cancellable, zip_decompress_up_to},
    descriptor::{Id, UnicodeString, Value as DescValue},
    layer::CHANNEL_TRANSPARENCY,
    resources::{VersionInfo, ids as res_ids},
};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

const PSD_SHEET_COLORS: [[f64; 3]; 7] = [
    [255.0, 0.0, 0.0], [255.0, 128.0, 0.0], [255.0, 255.0, 0.0], [128.0, 255.0, 64.0],
    [128.0, 128.0, 255.0], [200.0, 128.0, 255.0], [100.0, 100.0, 100.0],
];

const DEFAULT_HUE2_RANGES: [u8; 84] = [
    0x01, 0x3b, 0x01, 0x59, 0x00, 0x0f, 0x00, 0x2d, 0, 0, 0, 0, 0, 0,
    0x00, 0x0f, 0x00, 0x2d, 0x00, 0x4b, 0x00, 0x69, 0, 0, 0, 0, 0, 0,
    0x00, 0x4b, 0x00, 0x69, 0x00, 0x87, 0x00, 0xa5, 0, 0, 0, 0, 0, 0,
    0x00, 0x87, 0x00, 0xa5, 0x00, 0xc3, 0x00, 0xe1, 0, 0, 0, 0, 0, 0,
    0x00, 0xc3, 0x00, 0xe1, 0x00, 0xff, 0x01, 0x1d, 0, 0, 0, 0, 0, 0,
    0x00, 0xff, 0x01, 0x1d, 0x01, 0x3b, 0x01, 0x59, 0, 0, 0, 0, 0, 0,
];

#[derive(Clone, Copy, Debug)]
pub struct ClipTone {
    pub spec: ToneSpec,
    pub density: f32,
    pub ink: [f32; 3],
    pub paper: [f32; 3],
}

#[derive(Clone, Debug)]
pub enum ClipLayerExtra {
    Tone(ClipTone),
    ToneEffect,
    Draft,
    BorderEffect,
    Border { width: f64, rgb: [f32; 3] },
    DamagedMask,
    DamagedLayer,
    DamagedAreas,
    UnreadableLayer,
    VectorWithoutPixels,
    FrameWithoutPixels,
    ThreeDWithoutPixels,
    TransformedWithoutPixels,
    UnsupportedAdjustment(&'static str),
    Strokes(ClipStrokes),
    CloseMatchBlend(LayerBlend),
}

pub struct BuiltClipPsd {
    pub file: PsdFile,
    pub decoded_merged: Option<Vec<u8>>,
    pub layer_extras: Vec<Vec<ClipLayerExtra>>,
    pub has_timeline: bool,
}

struct ClipCanvas { width: u32, height: u32, dpi: Option<f64>, root_folder: i64 }

struct ClipLayer {
    main_id: i64, name: String, layer_folder: i64, first_child: i64, next_index: i64,
    composite: i64, opacity: i64, clip: i64, visibility: i64, lock: i64, select: i64,
    output_attribute: i64, offset_x: i64, offset_y: i64, render_offscr_x: i64, render_offscr_y: i64,
    mask_offset_x: i64, mask_offset_y: i64, mask_offscr_x: i64, mask_offscr_y: i64,
    render_mipmap: i64, mask_mipmap: i64, use_palette_color: i64, palette_rgb: Option<[i64; 3]>,
    draw_color_enable: i64, draw_color_rgb: [i64; 3], draw_color_sub_rgb: [i64; 3], paper_fill: bool,
    filter_info: Option<Vec<u8>>, gradation_info: Option<Vec<u8>>, effect_info: Option<Vec<u8>>,
    frame_mipmap: i64, has_text: bool, has_vector_fields: bool, has_3d: bool, shows_black_only: bool,
    animation_uuid: Option<Vec<u8>>, timeline_mipmap: i64, timeline_offscr_x: i64, timeline_offscr_y: i64, resizable_mipmap: i64,
    resizable_info: Option<Vec<u8>>,
}

struct ClipMetadata {
    canvas: ClipCanvas,
    preview_png: Option<Vec<u8>>,
    layers: HashMap<i64, ClipLayer>,
    mipmap_base: HashMap<i64, i64>,
    mipmap_offscreen: HashMap<i64, i64>,
    offscreen: HashMap<i64, (Vec<u8>, Vec<u8>)>,
    vector_data: HashMap<i64, Vec<Option<Vec<u8>>>>,
    brushes: HashMap<i64, ClipBrush>,
    cel_tracks: HashMap<Vec<u8>, Vec<u8>>,
    saved_seconds: Option<f64>,
    retained_bytes: u64,
}

impl ClipMetadata {
    fn offscreen_of(&self, mipmap_id: i64) -> Option<&(Vec<u8>, Vec<u8>)> {
        self.mipmap_base.get(&mipmap_id).and_then(|base| self.mipmap_offscreen.get(base)).and_then(|offscr| self.offscreen.get(offscr))
    }

    fn mipmap_extent(&self, mipmap_id: i64) -> Option<(&[u8], (u32, u32))> {
        let (key, attr) = self.offscreen_of(mipmap_id)?;
        parse_offscreen_attribute(attr).map(|attr| (key.as_slice(), (attr.width, attr.height)))
    }
}

enum OrderedEntry { FolderStart, FolderEnd(i64), Leaf(i64) }
struct GradientStop { rgb: [u32; 3], opacity: f64, position: f64, curved: bool }
struct GradientGeometry { repeat_mode: u32, shape: u32, start_x: f64, start_y: f64, end_x: f64, end_y: f64 }
enum ParsedGradation { FlatColor([f64; 3]), Gradient(Vec<GradientStop>, GradientGeometry) }

fn untf(unit: &[u8; 4], value: f64) -> DescValue { DescValue::UnitFloat { unit: *unit, value } }
fn en(type_id: &str, value: &str) -> DescValue { DescValue::Enumerated { type_id: Id::new(type_id), value: Id::new(value) } }
fn rgb_desc(rgb: [f64; 3]) -> DescValue {
    DescValue::Descriptor(Descriptor::new("RGBC").with("Rd  ", DescValue::Double(rgb[0])).with("Grn ", DescValue::Double(rgb[1])).with("Bl  ", DescValue::Double(rgb[2])))
}

fn map_sqlite_error(err: SqliteReadError, budget: u64) -> PsdImportError {
    match err {
        SqliteReadError::Cancelled => PsdImportError::Cancelled,
        SqliteReadError::LimitExceeded => PsdImportError::MemoryLimitExceeded { estimated_bytes: budget.saturating_add(1), budget_bytes: budget },
    }
}

fn col_i(t: &Table, r: &[Value], k: &str) -> Option<i64> { t.get(r, k).and_then(Value::as_int) }
fn col_f(t: &Table, r: &[Value], k: &str) -> Option<f64> { t.get(r, k).and_then(Value::as_real) }
fn col_on(t: &Table, r: &[Value], k: &str) -> bool { t.get(r, k).is_some_and(|v| !matches!(v, Value::Null)) }

fn take_s(t: &Table, r: &mut [Value], k: &str) -> Option<String> { match r.get_mut(t.col(k)?)? { Value::Text(s) => Some(std::mem::take(s)), _ => None } }
fn take_b(t: &Table, r: &mut [Value], k: &str) -> Option<Vec<u8>> { match r.get_mut(t.col(k)?)? { Value::Blob(b) => Some(std::mem::take(b)), _ => None } }

fn rgb_header(width: u32, height: u32, channels: u16) -> Header {
    Header { version: Version::Psb, reserved: [0; 6], channels, height, width, depth: 8, color_mode: ColorMode::Rgb }
}

fn parse_canvas_from_db(db: &Database<'_>, admission: &mut ClipAdmission, cancelled: &AtomicBool) -> Result<(ClipCanvas, Option<Vec<u8>>), PsdImportError> {
    let budget = admission.budget;
    let tbl = db.table_limited("Canvas", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?
        .ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio file has no Canvas table".into())))?;
    let row = tbl.rows.first().ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio Canvas table is empty".into())))?;
    let dpi = col_f(&tbl, row, "CanvasResolution").filter(|v| v.is_finite() && *v > 0.0);
    let pixels_per_unit = match col_i(&tbl, row, "CanvasUnit").unwrap_or(0) {
        0 => Some(1.0),
        1 => dpi.map(|d| d / 2.54),
        2 => dpi.map(|d| d / 25.4),
        3 => dpi,
        _ => None,
    };
    let Some(scale) = pixels_per_unit else {
        return Err(PsdImportError::Parse(PsdError::Invalid("Unsupported Clip Studio canvas unit".into())));
    };
    let px_w = col_f(&tbl, row, "CanvasWidth").unwrap_or(0.0) * scale;
    let px_h = col_f(&tbl, row, "CanvasHeight").unwrap_or(0.0) * scale;
    if !px_w.is_finite() || !px_h.is_finite() || px_w.round() < 1.0 || px_h.round() < 1.0 {
        return Err(PsdImportError::Parse(PsdError::Invalid("Invalid Clip Studio canvas dimensions".into())));
    }
    let to_u32 = |v: f64| if v.round() > f64::from(u32::MAX) { u32::MAX } else { v.round() as u32 };
    let canvas = ClipCanvas {
        width: to_u32(px_w),
        height: to_u32(px_h),
        dpi,
        root_folder: col_i(&tbl, row, "CanvasRootFolder").unwrap_or(0),
    };
    drop(tbl);
    let preview_png = db.table_limited("CanvasPreview", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?
        .and_then(|mut pt| std::mem::take(&mut pt.rows).iter_mut().find_map(|r| take_b(&pt, r, "ImageData").filter(|b| !b.is_empty())));
    if let Some(png) = &preview_png { admission.charge_retained(png.len() as u64)?; }
    Ok((canvas, preview_png))
}

fn parse_metadata(sqli: &[u8], limits: &PsdImportLimits, admission: &mut ClipAdmission, cancelled: &AtomicBool) -> Result<ClipMetadata, PsdImportError> {
    let budget = admission.budget;
    let db = crate::sqlite::open(sqli).ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio SQLite chunk is invalid".into())))?;
    let (canvas, preview_png) = parse_canvas_from_db(&db, admission, cancelled)?;
    preflight_header(&rgb_header(canvas.width, canvas.height, 3), limits)?;

    let mut lt = db.table_limited("Layer", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?
        .ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio file has no Layer table".into())))?;
    let mut layers = HashMap::with_capacity(lt.rows.len());
    let mut retained_bytes = 0u64;
    for mut row in std::mem::take(&mut lt.rows) {
        let r = &mut row;
        let Some(main_id) = col_i(&lt, r, "MainId").or_else(|| col_i(&lt, r, "_PW_ID")) else { continue };
        let palette_rgb = match (col_i(&lt, r, "LayerPaletteRed"), col_i(&lt, r, "LayerPaletteGreen"), col_i(&lt, r, "LayerPaletteBlue")) {
            (Some(rv), Some(gv), Some(bv)) => Some([rv, gv, bv]),
            _ => None,
        };
        let layer = ClipLayer {
            main_id,
            name: take_s(&lt, r, "LayerName").unwrap_or_default(),
            layer_folder: col_i(&lt, r, "LayerFolder").unwrap_or(0),
            first_child: col_i(&lt, r, "LayerFirstChildIndex").unwrap_or(0),
            next_index: col_i(&lt, r, "LayerNextIndex").unwrap_or(0),
            composite: col_i(&lt, r, "LayerComposite").unwrap_or(0),
            opacity: col_i(&lt, r, "LayerOpacity").unwrap_or(256),
            clip: col_i(&lt, r, "LayerClip").unwrap_or(0),
            visibility: col_i(&lt, r, "LayerVisibility").unwrap_or(1),
            lock: col_i(&lt, r, "LayerLock").unwrap_or(0),
            select: col_i(&lt, r, "LayerSelect").unwrap_or(0),
            output_attribute: col_i(&lt, r, "OutputAttribute").unwrap_or(0),
            offset_x: col_i(&lt, r, "LayerOffsetX").unwrap_or(0),
            offset_y: col_i(&lt, r, "LayerOffsetY").unwrap_or(0),
            render_offscr_x: col_i(&lt, r, "LayerRenderOffscrOffsetX").unwrap_or(0),
            render_offscr_y: col_i(&lt, r, "LayerRenderOffscrOffsetY").unwrap_or(0),
            mask_offset_x: col_i(&lt, r, "LayerMaskOffsetX").unwrap_or(0),
            mask_offset_y: col_i(&lt, r, "LayerMaskOffsetY").unwrap_or(0),
            mask_offscr_x: col_i(&lt, r, "LayerMaskOffscrOffsetX").unwrap_or(0),
            mask_offscr_y: col_i(&lt, r, "LayerMaskOffscrOffsetY").unwrap_or(0),
            render_mipmap: col_i(&lt, r, "LayerRenderMipmap").unwrap_or(0),
            timeline_mipmap: col_i(&lt, r, "TimeLineOriginalMipmap").unwrap_or(0),
            timeline_offscr_x: col_i(&lt, r, "TimeLineRenderOriginalOffsetX").unwrap_or(0),
            timeline_offscr_y: col_i(&lt, r, "TimeLineRenderOriginalOffsetY").unwrap_or(0),
            resizable_mipmap: col_i(&lt, r, "ResizableOriginalMipmap").unwrap_or(0),
            resizable_info: take_b(&lt, r, "ResizableImageInfo").filter(|b| !b.is_empty()),
            mask_mipmap: col_i(&lt, r, "LayerLayerMaskMipmap").unwrap_or(0),
            frame_mipmap: col_i(&lt, r, "ComicFrameLineMipmap").unwrap_or(0),
            use_palette_color: col_i(&lt, r, "LayerUsePaletteColor").unwrap_or(0),
            palette_rgb,
            draw_color_enable: col_i(&lt, r, "DrawColorEnable").unwrap_or(0),
            draw_color_rgb: [col_i(&lt, r, "DrawColorMainRed").unwrap_or(0), col_i(&lt, r, "DrawColorMainGreen").unwrap_or(0), col_i(&lt, r, "DrawColorMainBlue").unwrap_or(0)],
            draw_color_sub_rgb: [col_i(&lt, r, "DrawColorSubRed").unwrap_or(0), col_i(&lt, r, "DrawColorSubGreen").unwrap_or(0), col_i(&lt, r, "DrawColorSubBlue").unwrap_or(0)],
            paper_fill: col_on(&lt, r, "MonochromeFillInfo"),
            filter_info: take_b(&lt, r, "FilterLayerInfo").filter(|b| !b.is_empty()),
            gradation_info: take_b(&lt, r, "GradationFillInfo").filter(|b| !b.is_empty()),
            effect_info: take_b(&lt, r, "LayerEffectInfo").filter(|b| !b.is_empty()),
            has_text: col_on(&lt, r, "TextLayerString") || col_on(&lt, r, "TextLayerAttributes") || col_on(&lt, r, "TextLayerStringArray"),
            has_vector_fields: col_i(&lt, r, "VectorNormalStrokeIndex").unwrap_or(0) > 0
                || col_i(&lt, r, "VectorNormalFillIndex").unwrap_or(0) > 0
                || col_i(&lt, r, "VectorNormalBalloonIndex").unwrap_or(0) > 0,
            has_3d: col_on(&lt, r, "Layer3DObjectInfo") || col_on(&lt, r, "Layer3DModelData") || col_on(&lt, r, "Layer3DLayerInfo")
                || (col_i(&lt, r, "Manager3DOd").unwrap_or(0) > 0 && col_i(&lt, r, "FirstLayerObject").unwrap_or(0) > 0),
            shows_black_only: [col_i(&lt, r, "LayerColorTypeIndex"), col_i(&lt, r, "LayerColorTypeBlackChecked"), col_i(&lt, r, "LayerColorTypeWhiteChecked")] == [Some(1), Some(1), Some(0)],
            animation_uuid: (col_i(&lt, r, "AnimationFolder").unwrap_or(0) != 0)
                .then(|| take_s(&lt, r, "LayerUuid").unwrap_or_default().bytes().filter_map(|c| char::from(c).to_digit(16)).map(|d| d as u8).collect::<Vec<_>>().as_chunks::<2>().0.iter().map(|[hi, lo]| (hi << 4) | lo).collect()),
        };
        let kept = [&layer.filter_info, &layer.gradation_info, &layer.effect_info, &layer.resizable_info].into_iter().flatten().map(Vec::len).sum::<usize>() + layer.name.len();
        admission.charge_retained(kept as u64)?;
        retained_bytes += kept as u64;
        layers.insert(main_id, layer);
    }

    let load_pair = |name: &str, val_col: &str| -> Result<HashMap<i64, i64>, PsdImportError> {
        let mut map = HashMap::new();
        if let Some(tbl) = db.table_limited(name, SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))? {
            for r in &tbl.rows {
                if let (Some(id), Some(v)) = (col_i(&tbl, r, "MainId").or_else(|| col_i(&tbl, r, "_PW_ID")), col_i(&tbl, r, val_col)) {
                    map.insert(id, v);
                }
            }
        }
        Ok(map)
    };
    let mipmap_base = load_pair("Mipmap", "BaseMipmapInfo")?;
    let mipmap_offscreen = load_pair("MipmapInfo", "Offscreen")?;

    let mut offscreen = HashMap::new();
    if let Some(mut tbl) = db.table_limited("Offscreen", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))? {
        for mut row in std::mem::take(&mut tbl.rows) {
            let r = &mut row;
            if let (Some(id), Some(key), Some(attr)) = (
                col_i(&tbl, r, "MainId").or_else(|| col_i(&tbl, r, "_PW_ID")),
                take_b(&tbl, r, "BlockData").or_else(|| take_s(&tbl, r, "BlockData").map(String::into_bytes)),
                take_b(&tbl, r, "Attribute"),
            ) {
                admission.charge_retained((key.len() + attr.len()) as u64)?;
                retained_bytes += (key.len() + attr.len()) as u64;
                offscreen.insert(id, (key, attr));
            }
        }
    }
    let mut vector_rows = Vec::new();
    if let Some(mut tbl) = db.table_limited("VectorObjectList", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))? {
        for mut row in std::mem::take(&mut tbl.rows) {
            let Some(layer_id) = col_i(&tbl, &row, "LayerId") else { continue };
            let order = col_i(&tbl, &row, "MainId").unwrap_or(0);
            let key = take_b(&tbl, &mut row, "VectorData").or_else(|| take_s(&tbl, &mut row, "VectorData").map(String::into_bytes));
            let kept = key.as_ref().map_or(0, Vec::len) as u64;
            admission.charge_retained(kept)?;
            retained_bytes += kept;
            vector_rows.push((layer_id, order, key));
        }
    }
    vector_rows.sort_by_key(|&(layer_id, order, _)| (layer_id, order));
    let mut vector_data: HashMap<i64, Vec<Option<Vec<u8>>>> = HashMap::new();
    for (layer_id, _, key) in vector_rows { vector_data.entry(layer_id).or_default().push(key); }
    let brushes = {
        let graphs = db.table_limited("BrushEffectorGraphData", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?;
        db.table_limited("BrushStyle", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?
            .map(|styles| strokes::brushes(&styles, graphs.as_ref())).unwrap_or_default()
    };
    let brush_bytes = brushes.values().map(ClipBrush::retained_bytes).sum::<u64>();
    admission.charge_retained(brush_bytes)?;
    retained_bytes += brush_bytes;
    let mut cel_tracks = HashMap::new();
    if let Some(mut tbl) = db.table_limited("Track", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))? {
        for mut row in std::mem::take(&mut tbl.rows) {
            if col_i(&tbl, &row, "TrackKind") != Some(2000) { continue; }
            let mixer = take_b(&tbl, &mut row, "TrackActionMixer2").or_else(|| take_b(&tbl, &mut row, "TrackActionMixer"));
            if let (Some(uuid), Some(mixer)) = (take_b(&tbl, &mut row, "LayerUuidWithTrack"), mixer) {
                admission.charge_retained((uuid.len() + mixer.len()) as u64)?;
                retained_bytes += (uuid.len() + mixer.len()) as u64;
                cel_tracks.insert(uuid, mixer);
            }
        }
    }
    let saved_seconds = db.table_limited("TimeLine", SqliteLimits::with_budget(admission.remaining()), cancelled).map_err(|e| map_sqlite_error(e, budget))?
        .and_then(|tbl| tbl.rows.first().map(|r| col_f(&tbl, r, "CurrentFrame").unwrap_or(0.0) / col_f(&tbl, r, "FrameRate").unwrap_or(0.0)))
        .map(|seconds| if seconds.is_finite() { seconds } else { 0.0 });
    let mut meta = ClipMetadata { canvas, preview_png, layers, mipmap_base, mipmap_offscreen, offscreen, vector_data, brushes, cel_tracks, saved_seconds, retained_bytes };
    let root_extent = meta.layers.get(&meta.canvas.root_folder).and_then(|root| meta.mipmap_extent(root.render_mipmap)).map(|(_, extent)| extent);
    if let Some((width, height)) = root_extent.filter(|&(w, h)| w > 0 && h > 0) && (width, height) != (meta.canvas.width, meta.canvas.height) {
        preflight_header(&rgb_header(width, height, 3), limits)?;
        (meta.canvas.width, meta.canvas.height) = (width, height);
    }
    Ok(meta)
}

struct MixerNode<'a> { name: &'a [u8], attrs: Vec<(&'a [u8], &'a [u8])>, numbers: Vec<f64>, tags: Vec<&'a [u8]>, children: Vec<MixerNode<'a>> }

impl MixerNode<'_> {
    fn child(&self, name: &[u8]) -> Option<&Self> { self.children.iter().find(|c| c.name == name) }
    fn number(&self, name: &[u8]) -> Option<f64> { self.child(name)?.numbers.first().copied() }
}

fn le_u32(data: &[u8], at: usize) -> Option<usize> { Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize) }

fn mixer_value_width(kind: &[u8]) -> Option<usize> {
    Some(match kind.strip_suffix(b"[]").unwrap_or(kind) {
        b"null" => 0,
        b"Byte" | b"SByte" => 1,
        b"UInt16" | b"Int16" => 2,
        b"UInt32" | b"Int32" | b"Single" | b"String" => 4,
        b"Double" | b"Float2" => 8,
        b"Float3" => 12,
        b"Quat" => 16,
        b"Matrix44" => 64,
        _ => return None,
    })
}

fn parse_mixer_node<'a>(data: &'a [u8], at: usize, strings: &[&'a [u8]], sequential: bool, depth: usize) -> Option<(MixerNode<'a>, usize)> {
    let string = |bytes: &[u8], at: usize| strings.get(le_u32(bytes, at)?).copied();
    let (name_at, kind_at, attrs_at, children_at) = if sequential {
        let (kind_at, value_at) = (at.checked_add(4)?, at.checked_add(8)?);
        let kind = string(data, kind_at)?;
        let width = mixer_value_width(kind)?;
        let value_len = if kind.ends_with(b"[]") { le_u32(data, value_at)?.checked_mul(width)?.checked_add(4)? } else { width };
        let attrs_at = value_at.checked_add(value_len)?;
        (at, kind_at, attrs_at, attrs_at.checked_add(le_u32(data, attrs_at)?.checked_mul(8)?.checked_add(4)?)?)
    } else {
        let field = |off: usize| at.checked_add(le_u32(data, at.checked_add(off)?)?);
        (at.checked_add(12)?, field(0)?, field(4)?, field(8)?)
    };
    let (kind, raw) = (string(data, kind_at)?, data.get(kind_at.checked_add(4)?..attrs_at)?);
    let items = |width: usize| raw.get(4..).unwrap_or_default().chunks_exact(width).take(le_u32(raw, 0).unwrap_or(0));
    let numbers = match kind {
        b"Single" => raw.as_chunks::<4>().0.iter().take(1).map(|b| f64::from(f32::from_le_bytes(*b))).collect(),
        b"Single[]" => items(4).map(|b| f64::from(f32::from_le_bytes(b.try_into().unwrap_or_default()))).collect(),
        b"Double" => raw.as_chunks::<8>().0.iter().take(1).map(|b| f64::from_le_bytes(*b)).collect(),
        b"Double[]" => items(8).map(|b| f64::from_le_bytes(b.try_into().unwrap_or_default())).collect(),
        _ => Vec::new(),
    };
    let tags = if kind == b"String[]" { items(4).map(|b| string(b, 0)).collect::<Option<_>>()? } else { Vec::new() };
    let attrs = data.get(attrs_at.checked_add(4)?..)?.as_chunks::<8>().0.iter().take(le_u32(data, attrs_at)?).map(|p| Some((string(p, 0)?, string(p, 4)?))).collect::<Option<_>>()?;
    let (mut children, mut end) = (Vec::new(), children_at.checked_add(4)?);
    for _ in 0..le_u32(data, children_at)? {
        if depth >= 32 { return None; }
        let (child, next) = parse_mixer_node(data, end, strings, sequential, depth + 1)?;
        children.push(child);
        end = next;
    }
    Some((MixerNode { name: string(data, name_at)?, attrs, numbers, tags, children }, end))
}

fn saved_cel(doc: &[u8], seconds: f64) -> Option<Option<Vec<u8>>> {
    let (sequential, data) = match doc.split_at_checked(12)? {
        (b"cmt 0100binc", data) => (true, data),
        (b"cmt 0110binc", data) => (false, data),
        _ => return None,
    };
    let (mut pos, mut strings) = (8usize, Vec::new());
    for _ in 0..le_u32(data, 4)? {
        let len = usize::from(*data.get(pos)?);
        strings.push(data.get(pos + 1..pos + 1 + len)?);
        pos += 1 + len;
    }
    let (root, _) = parse_mixer_node(data, pos, &strings, sequential, 0)?;
    for clip in root.child(b"General")?.children.iter().filter(|c| c.name == b"ActionNodeClip") {
        let (time, motion) = (clip.child(b"TimeClip")?, clip.child(b"MotionClip")?);
        let (start, rate) = (time.number(b"Start")?, time.number(b"Rate")?);
        let tick = seconds * rate + 1e-6;
        if tick < start || tick >= time.number(b"End")? { continue; }
        let local = motion.number(b"Start")? + (tick - start) / rate * motion.number(b"Rate")?;
        let curve = clip.child(b"AnimInfo")?.children.iter().find(|c| c.name == b"FCurve" && c.attrs.contains(&(b"Type".as_slice(), b"ImageCelName".as_slice())))?;
        let frames = &curve.child(b"Frame")?.numbers;
        return Some(curve.child(b"Tag")?.tags.iter().zip(frames).take_while(|(_, frame)| **frame <= local).last().map(|(tag, _)| tag.to_vec()));
    }
    Some(None)
}

fn read_mixer(index: &ClipIndex, source: &dyn ReadAt, key: &[u8], admission: &ClipAdmission, cancelled: &AtomicBool) -> Result<Option<Vec<u8>>, PsdImportError> {
    let Some(&(offset, len)) = index.exta.get(key) else { return Ok(None) };
    admission.check_working(len)?;
    let packed = read_source_bounded(source, offset, len, admission.remaining(), cancelled)?;
    let limit = usize::try_from(admission.remaining().saturating_sub(len)).unwrap_or(usize::MAX);
    Ok(packed.get(4..).and_then(|zlib| zip_decompress_up_to(zlib, limit).ok()))
}

fn show_one_cel_per_animation_folder(meta: &mut ClipMetadata, index: &ClipIndex, source: &dyn ReadAt, admission: &ClipAdmission, cancelled: &AtomicBool) -> Result<(), PsdImportError> {
    let folders: Vec<(i64, Option<Vec<u8>>)> = meta.layers.values()
        .filter_map(|l| l.animation_uuid.as_ref().map(|uuid| (l.first_child, meta.cel_tracks.get(uuid).cloned())))
        .collect();
    for (first_child, mixer) in folders {
        check_cancelled(cancelled)?;
        let saved = match (mixer, meta.saved_seconds) {
            (Some(key), Some(seconds)) => read_mixer(index, source, &key, admission, cancelled)?.and_then(|doc| saved_cel(&doc, seconds)),
            _ => None,
        };
        let Some(saved) = saved else { continue };
        let (mut cur, mut seen, mut shown) = (first_child, HashSet::new(), false);
        while cur != 0 && seen.insert(cur) {
            let Some(cel) = meta.layers.get_mut(&cur) else { break };
            if shown || saved.as_deref() != Some(cel.name.as_bytes()) {
                cel.visibility &= !1;
            } else {
                shown = true;
            }
            cur = cel.next_index;
        }
    }
    Ok(())
}

fn collect_ordered_layers(meta: &ClipMetadata, max_layers: usize) -> Result<Vec<OrderedEntry>, PsdImportError> {
    let first_child = |folder_id: i64, visited: &mut HashSet<i64>| {
        if visited.insert(folder_id) { meta.layers.get(&folder_id).map_or(0, |folder| folder.first_child) } else { 0 }
    };
    let (mut out, mut visited, mut count) = (Vec::new(), HashSet::new(), 0usize);
    let root = meta.canvas.root_folder;
    let mut open = vec![(root, first_child(root, &mut visited), HashSet::new())];
    while let Some((folder_id, cur, siblings)) = open.last_mut() {
        let Some(layer) = (*cur != 0 && siblings.insert(*cur)).then(|| meta.layers.get(cur)).flatten() else {
            let folder_id = *folder_id;
            open.pop();
            if !open.is_empty() { out.push(OrderedEntry::FolderEnd(folder_id)); }
            continue;
        };
        let id = std::mem::replace(cur, layer.next_index);
        count += 1;
        if count > max_layers { return Err(PsdImportError::UnsupportedLayerCount { count, max: max_layers }); }
        if layer.layer_folder != 0 {
            out.push(OrderedEntry::FolderStart);
            open.push((id, first_child(id, &mut visited), HashSet::new()));
        } else {
            out.push(OrderedEntry::Leaf(id));
        }
    }
    Ok(out)
}

fn map_blend_mode(composite: i64) -> (BlendMode, bool) {
    let mode = match composite {
        0 => BlendMode::Normal, 1 => BlendMode::Darken, 2 => BlendMode::Multiply, 3 => BlendMode::ColorBurn,
        4 => BlendMode::LinearBurn, 5 => BlendMode::Subtract, 6 => BlendMode::DarkerColor, 7 => BlendMode::Lighten,
        8 => BlendMode::Screen, 9 | 10 => BlendMode::ColorDodge, 11 | 12 => BlendMode::LinearDodge,
        13 => BlendMode::LighterColor, 14 => BlendMode::Overlay, 15 => BlendMode::SoftLight, 16 => BlendMode::HardLight,
        17 => BlendMode::VividLight, 18 => BlendMode::LinearLight, 19 => BlendMode::PinLight, 20 => BlendMode::HardMix,
        21 => BlendMode::Difference, 22 => BlendMode::Exclusion, 23 => BlendMode::Hue, 24 => BlendMode::Saturation,
        25 => BlendMode::Color, 26 => BlendMode::Luminosity, 30 => BlendMode::PassThrough, 36 => BlendMode::Divide,
        _ => BlendMode::Unknown(*b"csp?"),
    };
    (mode, matches!(composite, 10 | 12))
}

fn utf16be_prefixed(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units { out.extend_from_slice(&u.to_be_bytes()); }
    out
}

fn solid_color_block(rgb: [f64; 3]) -> TaggedBlock {
    TaggedBlock::new(*b"SoCo", VersionedDescriptor::new(Descriptor::new("null").with("Clr ", rgb_desc(rgb))).to_bytes())
}

fn palette_color_block(rgb: [i64; 3]) -> TaggedBlock {
    let s = 255.0 / f64::from(u32::MAX);
    let c = [rgb[0].max(0) as f64 * s, rgb[1].max(0) as f64 * s, rgb[2].max(0) as f64 * s];
    let best = PSD_SHEET_COLORS.iter().enumerate()
        .min_by(|(_, a), (_, b)| {
            let d = |p: &[f64; 3]| (c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2) + (c[2] - p[2]).powi(2);
            d(a).total_cmp(&d(b))
        })
        .map_or(1u16, |(i, _)| (i + 1) as u16);
    let mut data = [0u8; 8];
    data[0..2].copy_from_slice(&best.to_be_bytes());
    TaggedBlock::new(*b"lclr", data.to_vec())
}

fn find_effect_payload<'a>(effect_info: &'a [u8], name: &str) -> Option<BinReader<'a>> {
    let needle = utf16be_prefixed(name);
    let idx = effect_info.windows(needle.len()).position(|w| w == needle.as_slice())?;
    Some(BinReader::new(&effect_info[idx + needle.len()..]))
}

fn border_effect(effect_info: &[u8]) -> Option<ClipLayerExtra> {
    let mut r = find_effect_payload(effect_info, "EffectEdge")?;
    if r.u32()? == 0 {
        return None;
    }
    let width = r.f64().filter(|w| w.is_finite() && *w > 0.0);
    let channel = |v: u32| f32::from((v >> 24) as u8) / 255.0;
    Some(match (width, r.u32(), r.u32(), r.u32()) {
        (Some(width), Some(red), Some(green), Some(blue)) => ClipLayerExtra::Border {
            width,
            rgb: [channel(red), channel(green), channel(blue)],
        },
        _ => ClipLayerExtra::BorderEffect,
    })
}

fn add_filter_blocks(blocks: &mut Vec<TaggedBlock>, extras: &mut Vec<ClipLayerExtra>, info: &[u8]) {
    let mut r = BinReader::new(info);
    let Some(filter_index) = r.u32() else { extras.push(ClipLayerExtra::UnsupportedAdjustment("")); return; };
    let declared = r.u32();
    let payload = &info[r.pos..];
    let sized = |len: usize| (declared == Some(len as u32) && payload.len() == len).then(|| BinReader::new(payload));
    let mut push_or_skip = |block: Option<TaggedBlock>, key: &'static str| match block {
        Some(block) => blocks.push(block),
        None => extras.push(ClipLayerExtra::UnsupportedAdjustment(key)),
    };
    match filter_index {
        1 => {
            let mut pr = BinReader::new(payload);
            if let (Some(b), Some(c)) = (pr.i32(), pr.i32()) {
                let desc = Descriptor::new("null")
                    .with("Vrsn", DescValue::Integer(1))
                    .with("Brgh", DescValue::Double(f64::from(b) * 100.0 / 255.0))
                    .with("Cntr", DescValue::Double(50.0 * (1.0 + f64::from(c) / 100.0).log2()))
                    .with("useLegacy", DescValue::Boolean(false));
                blocks.push(TaggedBlock::new(*b"CgEd", VersionedDescriptor::new(desc).to_bytes()));
            } else {
                extras.push(ClipLayerExtra::UnsupportedAdjustment("brit"));
            }
        }
        2 => {
            let mut entries = [[0u16, 255, 0, 255, 100]; 29];
            let mut pr = BinReader::new(payload);
            for entry in entries.iter_mut().take(4) {
                let (Some(bot), Some(mid), Some(top), Some(blk), Some(wht)) = (pr.u16(), pr.u16(), pr.u16(), pr.u16(), pr.u16()) else { break };
                let ratio = (f64::from(mid) - f64::from(bot)) / f64::from(top.saturating_sub(bot).max(1));
                let inv_gamma = if ratio > 0.0 { (-ratio.log2()).clamp(0.1, 10.26) } else { 1.0 };
                *entry = [bot / 256, top / 256, blk / 256, wht / 256, (inv_gamma * 100.0 + 0.5).clamp(1.0, 999.0) as u16];
            }
            let mut data = Vec::with_capacity(2 + 29 * 10);
            data.extend_from_slice(&2u16.to_be_bytes());
            for e in entries { for v in e { data.extend_from_slice(&v.to_be_bytes()); } }
            blocks.push(TaggedBlock::new(*b"levl", data));
        }
        3 => {
            if let Some(block) = encode_curve_block(payload) {
                blocks.push(block);
            } else {
                extras.push(ClipLayerExtra::UnsupportedAdjustment("curv"));
            }
        }
        4 => {
            let mut pr = BinReader::new(payload);
            if let (Some(h), Some(s), Some(l)) = (pr.i32(), pr.i32(), pr.i32()) {
                let mut data = Vec::with_capacity(16 + DEFAULT_HUE2_RANGES.len());
                data.extend_from_slice(&[0x00, 0x02, 0x00, 0x00, 0xff, 0xce, 0x00, 0x19, 0x00, 0x00]);
                for v in [h, s, l] { data.extend_from_slice(&(v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_be_bytes()); }
                data.extend_from_slice(&DEFAULT_HUE2_RANGES);
                blocks.push(TaggedBlock::new(*b"hue2", data));
            } else {
                extras.push(ClipLayerExtra::UnsupportedAdjustment("hue2"));
            }
        }
        5 => push_or_skip(sized(40).and_then(clip_color_balance_block), "blnc"),
        6 => blocks.push(TaggedBlock::new(*b"nvrt", vec![0u8; 4])),
        7 => push_or_skip(sized(4).and_then(|mut r| r.i32()).map(|level| level_block(*b"post", level)), "post"),
        8 => push_or_skip(sized(4).and_then(|mut r| r.i32()).map(|level| level_block(*b"thrs", level)), "thrs"),
        9 => match BinReader::new(payload).slice_prefixed().and_then(read_gradient_stops).filter(|stops| stops.len() >= 2) {
            Some(stops) => blocks.push(gradient_map_block(&stops)),
            None => extras.push(ClipLayerExtra::UnsupportedAdjustment("grdm")),
        },
        _ => extras.push(ClipLayerExtra::UnsupportedAdjustment("")),
    }
}

fn level_block(key: [u8; 4], level: i32) -> TaggedBlock {
    let mut data = (level.clamp(0, i32::from(u16::MAX)) as u16).to_be_bytes().to_vec();
    data.extend_from_slice(&[0, 0]);
    TaggedBlock::new(key, data)
}

fn clip_color_balance_block(mut r: BinReader<'_>) -> Option<TaggedBlock> {
    let preserve = r.u32()? != 0;
    let mut data = Vec::with_capacity(20);
    for _ in 0..9 {
        data.extend_from_slice(&(r.i32()?.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_be_bytes());
    }
    data.extend_from_slice(&[u8::from(preserve), 0]);
    Some(TaggedBlock::new(*b"blnc", data))
}

fn quad_bezier_y_for_x(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), x: f64) -> f64 {
    let (a, b, c) = (p0.0 - 2.0 * p1.0 + p2.0, p1.0 - p0.0, p0.0);
    let denom = -b - (b * b - a * (c - x)).max(0.0).sqrt();
    let t = if denom.abs() > 1e-12 { ((c - x) / denom).clamp(0.0, 1.0) }
        else if (p2.0 - p0.0).abs() > 1e-12 { ((x - p0.0) / (p2.0 - p0.0)).clamp(0.0, 1.0) }
        else { 0.0 };
    let u = 1.0 - t;
    u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1
}

fn eval_csp_curve_lut(pts: &[(u16, u16)]) -> [u8; 256] {
    let mut out = [0u8; 256];
    if pts.len() <= 2 {
        let (y0, y1) = (f64::from(pts.first().map_or(0, |p| p.1)), f64::from(pts.last().map_or(65535, |p| p.1)));
        for (xi, slot) in out.iter_mut().enumerate() {
            let y = y0 + f64::from((xi * 257) as u16) * (y1 - y0) / 65535.0;
            *slot = ((y + 0.5).clamp(0.0, 65535.0) as u32 / 256).min(255) as u8;
        }
        return out;
    }
    let mut ends = Vec::with_capacity(pts.len() - 1);
    ends.push((f64::from(pts[0].0), f64::from(pts[0].1)));
    for w in pts[1..pts.len() - 1].windows(2) {
        ends.push((0.5 * (f64::from(w[0].0) + f64::from(w[1].0)), 0.5 * (f64::from(w[0].1) + f64::from(w[1].1))));
    }
    ends.push((f64::from(pts[pts.len() - 1].0), f64::from(pts[pts.len() - 1].1)));
    let mut seg = 0usize;
    for (xi, slot) in out.iter_mut().enumerate() {
        let x = f64::from((xi * 257) as u16);
        while seg + 1 < ends.len() - 1 && x >= ends[seg + 1].0 { seg += 1; }
        let (s, m, e) = (ends[seg], (f64::from(pts[seg + 1].0), f64::from(pts[seg + 1].1)), ends[seg + 1]);
        let y = if (x - s.0).abs() < 1e-9 { s.1 } else if (x - e.0).abs() < 1e-9 { e.1 } else { quad_bezier_y_for_x(s, m, e, x) };
        *slot = ((y + 0.5).clamp(0.0, 65535.0) as u32 / 256).min(255) as u8;
    }
    out
}

fn encode_curve_block(payload: &[u8]) -> Option<TaggedBlock> {
    let mut channels = Vec::with_capacity(4);
    for ch in 0..4usize {
        let mut r = BinReader::new(payload.get(ch * 130..)?);
        let count = usize::from(r.u16()?).min(32);
        let mut pts = Vec::with_capacity(count);
        for _ in 0..count { pts.push((r.u16()?, r.u16()?)); }
        pts.sort_by_key(|p| p.0);
        if pts.is_empty() { pts.extend([(0, 0), (65535, 65535)]); }
        if pts[0].0 != 0 { pts.insert(0, (0, 0)); }
        if pts[pts.len() - 1].0 != 65535 { pts.push((65535, 65535)); }
        channels.push(pts);
    }
    let is_map = channels.iter().any(|c| c.len() > 2);
    let mut encoded: Vec<(u16, Vec<u8>)> = Vec::new();
    for (ch, pts) in channels.iter().enumerate() {
        if is_map {
            let lut = eval_csp_curve_lut(pts);
            if lut.iter().enumerate().any(|(i, &v)| v != i as u8) { encoded.push((ch as u16, lut.to_vec())); }
        } else {
            let pairs: Vec<(u16, u16)> = pts.iter().map(|&(x, y)| (y / 256, x / 256)).collect();
            if pairs != [(0, 0), (255, 255)] {
                let mut buf = Vec::with_capacity(2 + pairs.len() * 4);
                buf.extend_from_slice(&(pairs.len() as u16).to_be_bytes());
                for (y, x) in pairs { buf.extend_from_slice(&y.to_be_bytes()); buf.extend_from_slice(&x.to_be_bytes()); }
                encoded.push((ch as u16, buf));
            }
        }
    }
    let mut data = vec![u8::from(is_map)];
    data.extend_from_slice(&4u16.to_be_bytes());
    data.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    for (ch, body) in encoded { data.extend_from_slice(&ch.to_be_bytes()); data.extend_from_slice(&body); }
    Some(TaggedBlock::new(*b"curv", data))
}

fn read_gradient_stops(data: &[u8]) -> Option<Vec<GradientStop>> {
    let mut r = BinReader::new(data);
    let (header, stride, count) = (r.u32()? as usize, r.u32()?, r.u32()? as usize);
    if !matches!(header, 16 | 24) || stride != 28 || count > 1024 { return None; }
    r.slice(header - 12)?;
    let (mut stops, mut curve_points) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for _ in 0..count {
        let rgb = [r.u32()?, r.u32()?, r.u32()?];
        let (opacity, _, position) = (r.u32()?, r.u32()?, r.u32()?);
        curve_points.push(r.u32()?);
        stops.push(GradientStop { rgb, opacity: f64::from(opacity) / f64::from(u32::MAX), position: (f64::from(position) / 32768.0).min(1.0), curved: false });
    }
    for (stop, points) in stops.iter_mut().zip(curve_points) {
        for _ in 0..points { stop.curved |= (r.f64()? - r.f64()?).abs() > 1e-6; }
    }
    let visible: Vec<(f64, [u32; 3])> = stops.iter().filter(|s| s.opacity > 0.0).map(|s| (s.position, s.rgb)).collect();
    for stop in stops.iter_mut().filter(|s| s.opacity == 0.0) {
        if let Some(&(_, rgb)) = visible.iter().min_by(|a, b| (a.0 - stop.position).abs().total_cmp(&(b.0 - stop.position).abs())) { stop.rgb = rgb; }
    }
    Some(stops)
}

fn gradient_location(stop: &GradientStop) -> u32 {
    (stop.position * 4096.0).round() as u32
}

fn gradient_map_block(stops: &[GradientStop]) -> TaggedBlock {
    let mut data = vec![0, 1, 0, 0, 0, 0, 0, 0];
    data.extend_from_slice(&(stops.len() as u16).to_be_bytes());
    for stop in stops {
        data.extend_from_slice(&gradient_location(stop).to_be_bytes());
        data.extend_from_slice(&50u32.to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        for c in stop.rgb { data.extend_from_slice(&((c >> 16) as u16).to_be_bytes()); }
        data.extend_from_slice(&[0; 4]);
    }
    data.extend_from_slice(&(stops.len() as u16).to_be_bytes());
    for stop in stops {
        data.extend_from_slice(&gradient_location(stop).to_be_bytes());
        data.extend_from_slice(&50u32.to_be_bytes());
        data.extend_from_slice(&((stop.opacity * 255.0).round() as u16).to_be_bytes());
    }
    data.extend_from_slice(&[0; 4]);
    TaggedBlock::new(*b"grdm", data)
}

fn parse_gradation_info(blob: &[u8]) -> Option<ParsedGradation> {
    let mut r = BinReader::new(blob);
    let (_, _) = (r.u32()?, r.u32()?);
    let (mut stops, mut geom, mut flat) = (None, None, None);
    while r.remaining() > 0 {
        let Some(name) = r.utf16be() else { break };
        match name.as_str() {
            "GradationData" => stops = Some(read_gradient_stops(r.slice_prefixed()?)?),
            "GradationSettingAdd0001" => {
                let mut sr = BinReader::new(r.slice_prefixed()?);
                if sr.u32()? != 0 {
                    flat = Some([f64::from(sr.u32()? >> 24), f64::from(sr.u32()? >> 24), f64::from(sr.u32()? >> 24)]);
                }
            }
            "GradationSetting" => {
                let (repeat_mode, shape, _) = (r.u32()?, r.u32()?, r.u32()?);
                let (_, _, _) = (r.f64()?, r.f64()?, r.f64()?);
                geom = Some(GradientGeometry { repeat_mode, shape, start_x: r.f64()?, start_y: r.f64()?, end_x: r.f64()?, end_y: r.f64()? });
            }
            _ => {
                if flat.is_some() || (stops.is_some() && geom.is_some()) { break; }
                let len = r.u32()? as usize;
                if r.slice(len).is_none() { break; }
            }
        }
    }
    if let Some(rgb) = flat { return Some(ParsedGradation::FlatColor(rgb)); }
    Some(ParsedGradation::Gradient(stops?, geom?))
}

fn build_gradient_block(stops: &[GradientStop], geom: &GradientGeometry, layer: &ClipLayer, canvas: &ClipCanvas) -> TaggedBlock {
    if stops.len() < 2 || geom.repeat_mode != 0 || !matches!(geom.shape, 0 | 1) || stops.iter().any(|s| s.curved) {
        return TaggedBlock::new(*b"GdFl", Vec::new());
    }
    let (sx, sy) = (geom.start_x + layer.offset_x as f64, geom.start_y + layer.offset_y as f64);
    let (ex, ey) = (geom.end_x + layer.offset_x as f64, geom.end_y + layer.offset_y as f64);
    let (dx, dy) = (ex - sx, ey - sy);
    if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) { return TaggedBlock::new(*b"GdFl", Vec::new()); }
    let (w, h) = (f64::from(canvas.width.max(1)), f64::from(canvas.height.max(1)));
    let mut scale_pct = if (dx * h).abs() < (dy * w).abs() { dy.abs() / h } else { dx.abs() / w } * 100.0;
    let (psd_type, ox_px, oy_px) = if geom.shape == 0 {
        ("Lnr ", (ex + sx) * 0.5 - w * 0.5, (ey + sy) * 0.5 - h * 0.5)
    } else {
        scale_pct *= 2.0;
        ("Rdl ", sx - w * 0.5, sy - h * 0.5)
    };
    let (mut clrs, mut trns) = (Vec::with_capacity(stops.len()), Vec::with_capacity(stops.len()));
    for stop in stops {
        let lctn = gradient_location(stop) as i32;
        clrs.push(DescValue::Descriptor(
            Descriptor::new("Clrt").with("Clr ", rgb_desc(stop.rgb.map(|c| f64::from(c >> 24)))).with("Type", en("Clry", "UsrS"))
                .with("Lctn", DescValue::Integer(lctn)).with("Mdpn", DescValue::Integer(50)),
        ));
        trns.push(DescValue::Descriptor(
            Descriptor::new("TrnS").with("Opct", untf(b"#Prc", stop.opacity * 100.0))
                .with("Lctn", DescValue::Integer(lctn)).with("Mdpn", DescValue::Integer(50)),
        ));
    }
    let grad = Descriptor::new("Grdn").with("Nm  ", DescValue::Text(UnicodeString::new_nul("Gradient")))
        .with("GrdF", en("GrdF", "CstS")).with("Intr", DescValue::Double(4096.0))
        .with("Clrs", DescValue::List(clrs)).with("Trns", DescValue::List(trns));
    let ofst = Descriptor::new("Pnt ").with("Hrzn", untf(b"#Prc", ox_px * 100.0 / w)).with("Vrtc", untf(b"#Prc", oy_px * 100.0 / h));
    let root = Descriptor::new("null").with("Angl", untf(b"#Ang", -dy.atan2(dx).to_degrees()))
        .with("Type", en("GrdT", psd_type)).with("Algn", DescValue::Boolean(false))
        .with("Scl ", untf(b"#Prc", scale_pct)).with("Ofst", DescValue::Descriptor(ofst)).with("Grad", DescValue::Descriptor(grad));
    TaggedBlock::new(*b"GdFl", VersionedDescriptor::new(root).to_bytes())
}

enum BitmapLookup {
    Absent,
    Decoded(DecodedClipBitmap),
    Uncached,
    Damaged,
    Unreadable,
}

#[allow(clippy::too_many_arguments)]
fn resolve_and_decode_bitmap(
    meta: &ClipMetadata, index: &ClipIndex, source: &dyn ReadAt, mipmap_id: i64, is_mask: bool, shows_black_only: bool,
    layer_color: Option<LayerColor>, version: Version, max_dim: u32, admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<BitmapLookup, PsdImportError> {
    if mipmap_id == 0 { return Ok(BitmapLookup::Absent); }
    let Some((block_key, attr_bytes)) = meta.offscreen_of(mipmap_id) else { return Ok(BitmapLookup::Damaged) };
    let Some(&(offset, len)) = index.exta.get(block_key) else { return Ok(BitmapLookup::Uncached) };
    let Some(attr) = parse_offscreen_attribute(attr_bytes) else { return Ok(BitmapLookup::Damaged) };
    let Some(packing) = packing(&attr, is_mask, shows_black_only) else { return Ok(BitmapLookup::Unreadable) };
    admission.check_working(len)?;
    let raw = read_source_bounded(source, offset, len, admission.remaining(), cancelled)?;
    let Some(blocks) = parse_exta_blocks(&raw, cancelled)? else { return Ok(BitmapLookup::Damaged) };
    let retained = admission.retained;
    match decode_clip_bitmap(&attr, &blocks, raw.len() as u64, packing, layer_color, version, max_dim, admission, cancelled) {
        Err(PsdImportError::Parse(PsdError::Decompress(_) | PsdError::Invalid(_))) if is_mask => {
            admission.retained = retained;
            Ok(BitmapLookup::Damaged)
        }
        decoded => decoded.map(BitmapLookup::Decoded),
    }
}

fn decode_preview_source_rgba(png: &[u8], limits: &PsdImportLimits, available_budget: u64, cancelled: &AtomicBool) -> Result<Option<(u32, u32, Vec<u8>)>, PsdImportError> {
    check_cancelled(cancelled)?;
    let cap = usize::try_from(limits.project.asset_bytes.min(available_budget)).unwrap_or(usize::MAX);
    let decode_limits = DecodeLimits { source_bytes: cap, codec_bytes: cap, dimension: limits.project.dimension.min(layer_core::MAX_EXTENT) };
    let Ok(decoded) = read_photo_detailed_with_cancel(Cursor::new(png), decode_limits, cancelled) else {
        check_cancelled(cancelled)?;
        return Ok(None);
    };
    let source = decoded.source;
    let [sw, sh] = source.extent;
    if sw == 0 || sh == 0 || source.interpretation.channels == SourceChannels::Cmyk { return Ok(None); }
    let src_bytes = (sw as usize).checked_mul(sh as usize).and_then(|n| n.checked_mul(4))
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: available_budget })?;
    let row_band_bytes = u64::from(sw.div_ceil(TILE_SIZE) * TILE_SIZE) * u64::from(TILE_SIZE) * source.interpretation.pixel_bytes() as u64;
    let working = (source.resident_bytes() as u64).saturating_add(row_band_bytes).saturating_add(src_bytes as u64);
    if working > available_budget {
        return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: working, budget_bytes: available_budget });
    }
    let mut rgba = try_alloc_zeroed::<u8>(src_bytes, available_budget)?;
    let (channels, ch_count, depth) = (source.interpretation.channels, source.interpretation.channels.count(), source.interpretation.depth);
    let (mut rows, mut row_buf) = (source.rows(), vec![0u8; source.row_bytes()]);
    for y in 0..sh {
        if y & 63 == 0 { check_cancelled(cancelled)?; }
        if rows.read(y, &mut row_buf).is_err() { return Ok(None); }
        let sample = |idx: usize| -> u8 {
            match depth {
                SampleDepth::U8 => row_buf.get(idx).copied().unwrap_or(0),
                SampleDepth::U16 => row_buf.get(idx * 2..idx * 2 + 2).map_or(0, |b| (u16::from_le_bytes([b[0], b[1]]) >> 8) as u8),
                SampleDepth::F32 => row_buf.get(idx * 4..idx * 4 + 4).map_or(0, |b| (f32::from_le_bytes([b[0], b[1], b[2], b[3]]).clamp(0.0, 1.0) * 255.0).round() as u8),
                SampleDepth::F16 => 0,
            }
        };
        let row_dst = (y as usize) * (sw as usize) * 4;
        for x in 0..sw as usize {
            let (base, dst) = (x * ch_count, row_dst + x * 4);
            let px = match channels {
                SourceChannels::Gray => { let v = sample(base); [v, v, v, 255] }
                SourceChannels::GrayAlpha => { let v = sample(base); [v, v, v, sample(base + 1)] }
                SourceChannels::Rgb => [sample(base), sample(base + 1), sample(base + 2), 255],
                SourceChannels::Rgba => [sample(base), sample(base + 1), sample(base + 2), sample(base + 3)],
                SourceChannels::Cmyk => [0, 0, 0, 255],
            };
            rgba[dst..dst + 4].copy_from_slice(&px);
        }
    }
    Ok(Some((sw, sh, rgba)))
}

fn sample_bilinear(rgba: &[u8], sw: usize, y_tap: (usize, usize, f64), x: usize, tw_f: f64) -> [u8; 4] {
    let (y0, y1, wy) = y_tap;
    let max_sx = sw - 1;
    let fx = ((x as f64 + 0.5) * (sw as f64) / tw_f - 0.5).clamp(0.0, max_sx as f64);
    let (x0, x1, wx) = (fx.floor() as usize, (fx.floor() as usize + 1).min(max_sx), fx - fx.floor());
    let taps = [(y0 * sw + x0) * 4, (y0 * sw + x1) * 4, (y1 * sw + x0) * 4, (y1 * sw + x1) * 4];
    let lerp = |v: [f64; 4]| (v[0] * (1.0 - wx) + v[1] * wx) * (1.0 - wy) + (v[2] * (1.0 - wx) + v[3] * wx) * wy;
    let alphas = taps.map(|i| f64::from(rgba[i + 3]));
    let alpha = lerp(alphas);
    let even = alphas.iter().all(|&a| a == alphas[0]);
    let mut px = [0, 0, 0, alpha.round().clamp(0.0, 255.0) as u8];
    for c in 0..3 {
        let value = match (even, alpha > 0.0) {
            (true, _) => lerp(taps.map(|i| f64::from(rgba[i + c]))),
            (false, true) => lerp(taps.map(|i| f64::from(rgba[i + c]) * f64::from(rgba[i + 3]))) / alpha,
            (false, false) => 0.0,
        };
        px[c] = value.round().clamp(0.0, 255.0) as u8;
    }
    px
}

pub(crate) fn decode_preview_to_planes(
    png: Vec<u8>, target_w: u32, target_h: u32, limits: &PsdImportLimits,
    admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<(Vec<u8>, bool)>, PsdImportError> {
    let png_len = png.len() as u64;
    let decoded = decode_preview_source_rgba(&png, limits, admission.remaining(), cancelled);
    drop(png);
    admission.release_retained(png_len);
    let Some((sw, sh, src_rgba)) = decoded? else {
        return Ok(None);
    };
    preview_rgba_to_planes_with(sw, sh, src_rgba, target_w, target_h, admission, &mut || cancelled.load(Ordering::Relaxed)).map(Some)
}

pub(crate) fn preview_rgba_to_planes_with(
    sw: u32, sh: u32, src_rgba: Vec<u8>, target_w: u32, target_h: u32,
    admission: &mut ClipAdmission, poll: &mut dyn FnMut() -> bool,
) -> Result<(Vec<u8>, bool), PsdImportError> {
    const ALPHA_SCAN_CHUNK_PIXELS: usize = 16_384;
    let mut has_alpha = false;
    for chunk in src_rgba.chunks(ALPHA_SCAN_CHUNK_PIXELS * 4) {
        if poll() { return Err(PsdImportError::Cancelled); }
        if chunk.as_chunks::<4>().0.iter().any(|px| px[3] < 255) {
            has_alpha = true;
            break;
        }
    }
    let pixels = (target_w as usize).checked_mul(target_h as usize)
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget })?;
    let total = pixels.checked_mul(if has_alpha { 4 } else { 3 })
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: admission.budget })?;
    let combined = (src_rgba.len() as u64).saturating_add(total as u64);
    admission.check_working(combined)?;
    let decoded_rgba = (pixels as u64).saturating_mul(4);
    admission.charge_decoded(decoded_rgba)?;
    let mut planes = try_alloc_zeroed::<u8>(total, admission.budget)?;
    let (r_p, rest) = planes.split_at_mut(pixels);
    let (g_p, rest) = rest.split_at_mut(pixels);
    let (same_size, tw, th) = (sw == target_w && sh == target_h, target_w as usize, target_h as usize);
    let (sw_u, max_sy) = (sw as usize, (sh - 1) as usize);
    let (sh_f, tw_f, th_f) = (f64::from(sh), f64::from(target_w), f64::from(target_h));
    if has_alpha {
        let (b_p, a_p) = rest.split_at_mut(pixels);
        for y in 0..th {
            if y & 63 == 0 && poll() { return Err(PsdImportError::Cancelled); }
            let fy = ((y as f64 + 0.5) * sh_f / th_f - 0.5).clamp(0.0, max_sy as f64);
            let y_tap = (fy.floor() as usize, (fy.floor() as usize + 1).min(max_sy), fy - fy.floor());
            for x in 0..tw {
                let i = y * tw + x;
                let px = if same_size {
                    let s = i * 4;
                    [src_rgba[s], src_rgba[s + 1], src_rgba[s + 2], src_rgba[s + 3]]
                } else {
                    sample_bilinear(&src_rgba, sw_u, y_tap, x, tw_f)
                };
                let (a, inv) = (u32::from(px[3]), 255 - u32::from(px[3]));
                r_p[i] = ((u32::from(px[0]) * a + 255 * inv + 127) / 255) as u8;
                g_p[i] = ((u32::from(px[1]) * a + 255 * inv + 127) / 255) as u8;
                b_p[i] = ((u32::from(px[2]) * a + 255 * inv + 127) / 255) as u8;
                a_p[i] = px[3];
            }
        }
    } else {
        for y in 0..th {
            if y & 63 == 0 && poll() { return Err(PsdImportError::Cancelled); }
            let fy = ((y as f64 + 0.5) * sh_f / th_f - 0.5).clamp(0.0, max_sy as f64);
            let y_tap = (fy.floor() as usize, (fy.floor() as usize + 1).min(max_sy), fy - fy.floor());
            for x in 0..tw {
                let i = y * tw + x;
                let px = if same_size {
                    let s = i * 4;
                    [src_rgba[s], src_rgba[s + 1], src_rgba[s + 2], 255]
                } else {
                    sample_bilinear(&src_rgba, sw_u, y_tap, x, tw_f)
                };
                r_p[i] = px[0];
                g_p[i] = px[1];
                rest[i] = px[2];
            }
        }
    }
    drop(src_rgba);
    admission.charge_retained(total as u64)?;
    Ok((planes, has_alpha))
}

fn blank_channels() -> Vec<ChannelData> {
    [CHANNEL_TRANSPARENCY, 0, 1, 2].into_iter().map(|id| ChannelData::new(id, Some(Compression::Raw), Vec::new())).collect()
}

pub fn build_psd_from_clip(source: &dyn ReadAt, index: &ClipIndex, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<BuiltClipPsd, PsdImportError> {
    check_cancelled(cancelled)?;
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let mut admission = ClipAdmission::new(budget);
    admission.charge_retained(index.sqli.1)?;
    let sqli = read_source_bounded(source, index.sqli.0, index.sqli.1, index.sqli.1, cancelled)?;
    let sqli_len = sqli.len() as u64;
    let mut meta = parse_metadata(&sqli, limits, &mut admission, cancelled)?;
    drop(sqli);
    admission.release_retained(sqli_len);
    show_one_cel_per_animation_folder(&mut meta, index, source, &admission, cancelled)?;
    let has_timeline = meta.saved_seconds.is_some();

    let ordered = collect_ordered_layers(&meta, limits.project.layers)?;
    let max_dim = limits.project.dimension.min(layer_core::MAX_EXTENT);
    let mut records = Vec::with_capacity(ordered.len());
    let mut layer_extras = Vec::with_capacity(ordered.len());

    for entry in ordered {
        check_cancelled(cancelled)?;
        match entry {
            OrderedEntry::FolderStart => {
                let mut lsct = SectionType::BoundingDivider.as_u32().to_be_bytes().to_vec();
                lsct.extend_from_slice(b"8BIM");
                lsct.extend_from_slice(&BlendMode::Normal.key());
                records.push(LayerRecord {
                    rect: Rect::default(), channels: blank_channels(), blend_mode: BlendMode::Normal, opacity: 0,
                    clipping: 0, flags: LayerFlags(LayerFlags::HIDDEN), filler: 0, mask: MaskData::None,
                    blending_ranges: BlendingRanges::full(4), name: b"</Layer set>".to_vec(),
                    blocks: vec![TaggedBlock::new(*b"lsct", lsct), TaggedBlock::new(*b"luni", utf16be_prefixed("</Layer set>"))],
                    extra_trailing: Vec::new(),
                });
                layer_extras.push(Vec::new());
            }
            OrderedEntry::FolderEnd(id) | OrderedEntry::Leaf(id) => {
                let is_folder = matches!(entry, OrderedEntry::FolderEnd(_));
                if let Some(layer) = meta.layers.get(&id) {
                    let (rec, mut extras) = build_layer_record(layer, is_folder, &meta, index, source, Version::Psb, max_dim, &mut admission, cancelled)?;
                    let frame_line = build_frame_line_record(layer, &mut extras, &meta, index, source, Version::Psb, max_dim, &mut admission, cancelled)?;
                    records.push(rec);
                    layer_extras.push(extras);
                    if let Some(rec) = frame_line {
                        records.push(rec);
                        layer_extras.push(Vec::new());
                    }
                }
            }
        }
    }

    let mut resources = Vec::new();
    if let Some(dpi) = meta.canvas.dpi {
        let fixed = (dpi * 65536.0).round().clamp(1.0, f64::from(u32::MAX)) as u32;
        resources.push(ImageResource {
            signature: *b"8BIM", id: res_ids::RESOLUTION_INFO, name: Vec::new(),
            data: ResolutionInfo { h_res_fixed: fixed, h_res_unit: 1, width_unit: 2, v_res_fixed: fixed, v_res_unit: 1, height_unit: 2 }.to_bytes(),
        });
    }

    let (canvas_w, canvas_h, preview_png, meta_retained) = (meta.canvas.width, meta.canvas.height, meta.preview_png.take(), meta.retained_bytes);
    drop(meta);
    admission.release_retained(meta_retained);
    let preview_planes = match preview_png {
        Some(png) => decode_preview_to_planes(png, canvas_w, canvas_h, limits, &mut admission, cancelled)?,
        None => None,
    };
    resources.push(ImageResource {
        signature: *b"8BIM", id: res_ids::VERSION_INFO, name: Vec::new(),
        data: VersionInfo {
            version: 1, has_real_merged_data: preview_planes.is_some(),
            writer: UnicodeString::new("Clip Studio"), reader: UnicodeString::new("Clip Studio"), file_version: 1,
        }.to_bytes(),
    });
    let (channels, merged_alpha, decoded_merged) = match preview_planes {
        Some((planes, has_alpha)) => (if has_alpha { 4u16 } else { 3u16 }, has_alpha, Some(planes)),
        None => (3u16, false, None),
    };

    let file = PsdFile {
        header: rgb_header(canvas_w, canvas_h, channels),
        color_mode_data: Vec::new(), resources,
        layer_info: Some(LayerInfo { layers: records, merged_alpha, padding: None }),
        layer_info_placement: LayerInfoPlacement::Section,
        global_layer_mask: None, global_blocks: Vec::new(), layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, Vec::new()), write_as_psb: false,
    };
    Ok(BuiltClipPsd { file, decoded_merged, layer_extras, has_timeline })
}

fn placed_rect(bmp: &DecodedClipBitmap, dx: i64, dy: i64) -> Rect {
    let place = |base: i32, delta: i64| i64::from(base).saturating_add(delta).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Rect::from_xywh(place(bmp.offset_x, dx), place(bmp.offset_y, dy), bmp.width, bmp.height)
}

struct Placement {
    origin: [f64; 2],
    u_vec: [f64; 2],
    v_vec: [f64; 2],
    repeat: bool,
}

enum StoredOriginal { InPlace, Placed(Placement), Transformed }

fn resizable_placement(info: &[u8], (width, height): (u32, u32)) -> Option<Placement> {
    if width == 0 || height == 0 {
        return None;
    }
    let mut r = BinReader::new(info);
    let header: Vec<u32> = (0..8).map(|_| r.u32()).collect::<Option<_>>()?;
    let size = (r.u32()?, r.u32()?);
    r.slice(56)?;
    let flags: Vec<u32> = (0..6).map(|_| r.u32()).collect::<Option<_>>()?;
    let quad: Vec<f64> = (0..8).map(|_| r.f64()).collect::<Option<_>>()?;
    let &[tl_x, tl_y, tr_x, tr_y, bl_x, bl_y, br_x, br_y] = quad.as_slice() else { return None };
    if header[0] != 120 || size != (width, height) || !quad.iter().all(|v| v.is_finite()) {
        return None;
    }
    let repeat = match (header[4], header[5], flags[5]) {
        (0, 0, 0) => false,
        (1, 3, 0 | 1) => true,
        _ => return None,
    };
    let (du, dv) = ([tr_x - tl_x, tr_y - tl_y], [bl_x - tl_x, bl_y - tl_y]);
    let span = du[0].hypot(du[1]) + dv[0].hypot(dv[1]);
    let tol = 1e-4 * span.max(1.0);
    if (tl_x + du[0] + dv[0] - br_x).abs() > tol || (tl_y + du[1] + dv[1] - br_y).abs() > tol {
        return None;
    }
    let (w, h) = (f64::from(width), f64::from(height));
    let (u_vec, v_vec) = ([du[0] / w, du[1] / w], [dv[0] / h, dv[1] / h]);
    let (u_len, v_len) = (u_vec[0].hypot(u_vec[1]), v_vec[0].hypot(v_vec[1]));
    let det = u_vec[0] * v_vec[1] - u_vec[1] * v_vec[0];
    (u_len > 1e-6 && v_len > 1e-6 && det.abs() > 1e-6 * u_len * v_len)
        .then_some(Placement { origin: [tl_x, tl_y], u_vec, v_vec, repeat })
}

fn stored_original(layer: &ClipLayer, meta: &ClipMetadata, index: &ClipIndex) -> Option<StoredOriginal> {
    let stored = |mipmap_id| meta.mipmap_extent(mipmap_id).filter(|(key, _)| index.exta.contains_key(*key)).map(|(_, extent)| extent);
    match (stored(layer.timeline_mipmap), stored(layer.resizable_mipmap)) {
        (Some(extent), _) if (layer.timeline_offscr_x, layer.timeline_offscr_y) == (layer.render_offscr_x, layer.render_offscr_y)
            && meta.mipmap_extent(layer.render_mipmap).map(|(_, render)| render) == Some(extent) => Some(StoredOriginal::InPlace),
        (Some(_), _) => Some(StoredOriginal::Transformed),
        (None, Some(extent)) => Some(layer.resizable_info.as_deref().and_then(|info| resizable_placement(info, extent)).map_or(StoredOriginal::Transformed, StoredOriginal::Placed)),
        (None, None) => None,
    }
}

enum ResampleGrid {
    Direct {
        planes: Vec<Vec<u8>>,
        offset_x: i64,
        offset_y: i64,
        src_w: usize,
        src_h: usize,
        grid_w: usize,
        grid_h: usize,
    },
    Mip {
        texels: Vec<[f32; 4]>,
        grid_w: usize,
        grid_h: usize,
    },
}

impl ResampleGrid {
    fn dims(&self) -> (usize, usize) {
        match self {
            Self::Direct { grid_w, grid_h, .. } | Self::Mip { grid_w, grid_h, .. } => (*grid_w, *grid_h),
        }
    }

    fn texel(&self, ix: usize, iy: usize) -> [f32; 4] {
        match self {
            Self::Direct { planes, offset_x, offset_y, src_w, src_h, .. } => {
                let (lx, ly) = (ix as i64 - *offset_x, iy as i64 - *offset_y);
                if lx < 0 || ly < 0 || lx >= *src_w as i64 || ly >= *src_h as i64 {
                    return [0.0; 4];
                }
                let i = ly as usize * *src_w + lx as usize;
                let a = planes[0][i];
                if a == 0 { return [0.0; 4]; }
                if a == 255 { return [1.0, f32::from(planes[1][i]), f32::from(planes[2][i]), f32::from(planes[3][i])]; }
                let alpha = f32::from(a) * (1.0 / 255.0);
                [alpha, f32::from(planes[1][i]) * alpha, f32::from(planes[2][i]) * alpha, f32::from(planes[3][i]) * alpha]
            }
            Self::Mip { texels, grid_w, .. } => texels[iy * *grid_w + ix],
        }
    }

    fn sample_bilinear(&self, gu: f64, gv: f64, repeat: bool) -> [f32; 4] {
        let (gw, gh) = self.dims();
        let (su, sv) = (gu - 0.5, gv - 0.5);
        let (u0, v0) = (su.floor() as i64, sv.floor() as i64);
        let (fu, fv) = ((su - su.floor()) as f32, (sv - sv.floor()) as f32);
        let idx = |v: i64, lim: usize| -> usize {
            if repeat { v.rem_euclid(lim as i64) as usize } else { v.clamp(0, lim as i64 - 1) as usize }
        };
        let (x0, x1) = (idx(u0, gw), idx(u0 + 1, gw));
        let (y0, y1) = (idx(v0, gh), idx(v0 + 1, gh));
        let [a, b, c, d] = [self.texel(x0, y0), self.texel(x1, y0), self.texel(x0, y1), self.texel(x1, y1)];
        std::array::from_fn(|k| (a[k] * (1.0 - fu) + b[k] * fu) * (1.0 - fv) + (c[k] * (1.0 - fu) + d[k] * fu) * fv)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_area_mip(
    planes: &[Vec<u8>], bmp: &DecodedClipBitmap, source_size: (u32, u32), mip_w: usize, mip_h: usize,
    budget: u64, cancelled: &AtomicBool,
) -> Result<Vec<[f32; 4]>, PsdImportError> {
    let (src_w, src_h) = (bmp.width as usize, bmp.height as usize);
    let (w_i, h_i) = (i64::from(source_size.0), i64::from(source_size.1));
    let (scale_x, scale_y) = (mip_w as f64 / f64::from(source_size.0), mip_h as f64 / f64::from(source_size.1));
    let mut mip = try_alloc_zeroed::<[f32; 4]>(mip_w * mip_h, budget)?;
    let mut row_acc = try_alloc_zeroed::<[f64; 4]>(mip_w, budget)?;
    for ly in 0..src_h {
        if ly & 63 == 0 { check_cancelled(cancelled)?; }
        let sy = i64::from(bmp.offset_y) + ly as i64;
        if sy < 0 || sy >= h_i { continue; }
        row_acc.fill([0.0; 4]);
        let row_base = ly * src_w;
        for lx in 0..src_w {
            let i = row_base + lx;
            let a = u32::from(planes[0][i]);
            if a == 0 { continue; }
            let sx = i64::from(bmp.offset_x) + lx as i64;
            if sx < 0 || sx >= w_i { continue; }
            let af = f64::from(a) / 255.0;
            let p = [af, f64::from(planes[1][i]) * af, f64::from(planes[2][i]) * af, f64::from(planes[3][i]) * af];
            let (x0, x1) = (sx as f64 * scale_x, (sx + 1) as f64 * scale_x);
            let mx0 = (x0.floor() as usize).min(mip_w - 1);
            let split = (mx0 + 1) as f64;
            if x1 <= split || mx0 + 1 >= mip_w {
                let w = x1 - x0;
                for k in 0..4 { row_acc[mx0][k] += p[k] * w; }
            } else {
                let (w0, w1) = (split - x0, x1 - split);
                for k in 0..4 {
                    row_acc[mx0][k] += p[k] * w0;
                    row_acc[mx0 + 1][k] += p[k] * w1;
                }
            }
        }
        let (y0, y1) = (sy as f64 * scale_y, (sy + 1) as f64 * scale_y);
        let my0 = (y0.floor() as usize).min(mip_h - 1);
        let split = (my0 + 1) as f64;
        if y1 <= split || my0 + 1 >= mip_h {
            let w = y1 - y0;
            let dst = &mut mip[my0 * mip_w..(my0 + 1) * mip_w];
            for (d, s) in dst.iter_mut().zip(&row_acc) {
                for k in 0..4 { d[k] += (s[k] * w) as f32; }
            }
        } else {
            let (w0, w1) = (split - y0, y1 - split);
            let (lo, hi) = mip.split_at_mut((my0 + 1) * mip_w);
            for ((d0, d1), s) in lo[my0 * mip_w..].iter_mut().zip(hi[..mip_w].iter_mut()).zip(&row_acc) {
                for k in 0..4 {
                    d0[k] += (s[k] * w0) as f32;
                    d1[k] += (s[k] * w1) as f32;
                }
            }
        }
    }
    Ok(mip)
}

#[allow(clippy::too_many_arguments)]
fn place_original(
    bmp: DecodedClipBitmap, source_size: (u32, u32), placement: &Placement, offset: (i64, i64), canvas: &ClipCanvas,
    max_dim: u32, admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<(Rect, Vec<ChannelData>)>, PsdImportError> {
    let origin = [placement.origin[0] + offset.0 as f64, placement.origin[1] + offset.1 as f64];
    let (u_vec, v_vec) = (placement.u_vec, placement.v_vec);
    if !placement.repeat && u_vec == [1.0, 0.0] && v_vec == [0.0, 1.0] && origin[0].fract() == 0.0 && origin[1].fract() == 0.0 {
        return Ok(Some((placed_rect(&bmp, origin[0] as i64, origin[1] as i64), bmp.channels)));
    }
    let (w_f, h_f) = (f64::from(source_size.0), f64::from(source_size.1));
    let bx0 = (f64::from(bmp.offset_x) - 1.0).clamp(0.0, w_f);
    let by0 = (f64::from(bmp.offset_y) - 1.0).clamp(0.0, h_f);
    let bx1 = (f64::from(bmp.offset_x) + f64::from(bmp.width) + 1.0).clamp(bx0, w_f);
    let by1 = (f64::from(bmp.offset_y) + f64::from(bmp.height) + 1.0).clamp(by0, h_f);
    let source_retained = bmp.channels.iter().map(|ch| ch.data.len() as u64).sum::<u64>();
    let (left, top, right, bottom) = if placement.repeat {
        (0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height))
    } else {
        if bx1 <= bx0 || by1 <= by0 {
            admission.release_retained(source_retained);
            return Ok(Some((Rect::default(), blank_channels())));
        }
        let corner = |u: f64, v: f64| [origin[0] + u * u_vec[0] + v * v_vec[0], origin[1] + u * u_vec[1] + v * v_vec[1]];
        let corners = [corner(bx0, by0), corner(bx1, by0), corner(bx0, by1), corner(bx1, by1)];
        let min_x = corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
        let max_x = corners.iter().map(|c| c[0]).fold(f64::NEG_INFINITY, f64::max);
        let min_y = corners.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
        let max_y = corners.iter().map(|c| c[1]).fold(f64::NEG_INFINITY, f64::max);
        (min_x.floor(), min_y.floor(), max_x.ceil(), max_y.ceil())
    };
    let (out_w, out_h) = (right - left, bottom - top);
    if !(1.0..=f64::from(max_dim)).contains(&out_w) || !(1.0..=f64::from(max_dim)).contains(&out_h) || left.abs() > f64::from(i32::MAX) || top.abs() > f64::from(i32::MAX) {
        admission.release_retained(source_retained);
        return Ok(None);
    }
    let det = u_vec[0] * v_vec[1] - u_vec[1] * v_vec[0];
    let (du_dx, du_dy, dv_dx, dv_dy) = (v_vec[1] / det, -v_vec[0] / det, -u_vec[1] / det, u_vec[0] / det);
    let (step_u, step_v) = (du_dx.hypot(du_dy), dv_dx.hypot(dv_dy));
    let use_mip = step_u > 2.0 || step_v > 2.0;
    let mip_dim = |src: u32, step: f64| -> usize {
        if step > 2.0 {
            (2.0 * f64::from(src) / step).floor().clamp(1.0, f64::from(src / 2).max(1.0)) as usize
        } else {
            src as usize
        }
    };
    let (mip_w, mip_h) = if use_mip {
        (mip_dim(source_size.0, step_u), mip_dim(source_size.1, step_v))
    } else {
        (source_size.0 as usize, source_size.1 as usize)
    };
    let (out_w, out_h, src_w, src_h) = (out_w as usize, out_h as usize, bmp.width as usize, bmp.height as usize);
    let (src_bytes, out_bytes) = ((src_w as u64) * (src_h as u64) * 4, (out_w as u64) * (out_h as u64) * 4);
    let working_bytes = if use_mip {
        let mip_bytes = (mip_w as u64).saturating_mul(mip_h as u64).saturating_mul(16);
        let row_bytes = (mip_w as u64).saturating_mul(32);
        src_bytes.saturating_add(mip_bytes).saturating_add(row_bytes).max(mip_bytes.saturating_add(out_bytes))
    } else {
        src_bytes.saturating_add(out_bytes)
    };
    admission.charge_decoded(out_bytes)?;
    admission.check_working(working_bytes)?;
    let layout = PlaneLayout { planes: 1, width: src_w, height: src_h, depth: 8, version: Version::Psb };
    let planes = bmp.channels.iter().map(|ch| decode_planes_cancellable(Compression::Rle, &ch.data, &layout, cancelled)).collect::<Result<Vec<_>, _>>().map_err(PsdImportError::Parse)?;
    admission.release_retained(source_retained);
    let grid = if use_mip {
        let texels = build_area_mip(&planes, &bmp, source_size, mip_w, mip_h, admission.budget, cancelled)?;
        drop(planes);
        ResampleGrid::Mip { texels, grid_w: mip_w, grid_h: mip_h }
    } else {
        ResampleGrid::Direct {
            planes,
            offset_x: i64::from(bmp.offset_x),
            offset_y: i64::from(bmp.offset_y),
            src_w,
            src_h,
            grid_w: source_size.0 as usize,
            grid_h: source_size.1 as usize,
        }
    };
    let (scale_u, scale_v) = (grid.dims().0 as f64 / w_f, grid.dims().1 as f64 / h_f);
    let (base_tx, base_ty) = (
        ((du_dx * scale_u).hypot(dv_dx * scale_v) - 1e-6).ceil().clamp(1.0, 2.0) as usize,
        ((du_dy * scale_u).hypot(dv_dy * scale_v) - 1e-6).ceil().clamp(1.0, 2.0) as usize,
    );
    let (half_u, half_v) = (0.5 * (du_dx.abs() + du_dy.abs()), 0.5 * (dv_dx.abs() + dv_dy.abs()));
    let mut out = (0..4).map(|_| try_alloc_zeroed::<u8>(out_w * out_h, admission.budget)).collect::<Result<Vec<_>, _>>()?;
    for row in 0..out_h {
        if row & 63 == 0 { check_cancelled(cancelled)?; }
        let py = top + row as f64;
        let dy_c = py + 0.5 - origin[1];
        for col in 0..out_w {
            let px = left + col as f64;
            let dx_c = px + 0.5 - origin[0];
            let (tx_n, ty_n) = if placement.repeat {
                (base_tx, base_ty)
            } else {
                let uc = du_dx * dx_c + du_dy * dy_c;
                let vc = dv_dx * dx_c + dv_dy * dy_c;
                if uc <= bx0 - half_u || uc >= bx1 + half_u || vc <= by0 - half_v || vc >= by1 + half_v {
                    continue;
                }
                if uc < half_u || uc > w_f - half_u || vc < half_v || vc > h_f - half_v {
                    (base_tx.max(4), base_ty.max(4))
                } else {
                    (base_tx, base_ty)
                }
            };
            let mut sum = [0.0f32; 4];
            for ty in 0..ty_n {
                let dy = py + (ty as f64 + 0.5) / ty_n as f64 - origin[1];
                for tx in 0..tx_n {
                    let dx = px + (tx as f64 + 0.5) / tx_n as f64 - origin[0];
                    let u = du_dx * dx + du_dy * dy;
                    let v = dv_dx * dx + dv_dy * dy;
                    if !placement.repeat && (u < 0.0 || u >= w_f || v < 0.0 || v >= h_f) {
                        continue;
                    }
                    let sample = grid.sample_bilinear(u * scale_u, v * scale_v, placement.repeat);
                    for (total, val) in sum.iter_mut().zip(sample) {
                        *total += val;
                    }
                }
            }
            let alpha = (sum[0] / (tx_n * ty_n) as f32).clamp(0.0, 1.0);
            let i = row * out_w + col;
            out[0][i] = (alpha * 255.0).round() as u8;
            for (plane, total) in out[1..].iter_mut().zip(&sum[1..]) {
                plane[i] = if sum[0] > 0.0 { (total / sum[0]).round().clamp(0.0, 255.0) as u8 } else { 0 };
            }
        }
    }
    drop(grid);
    let mut channels = Vec::with_capacity(4);
    for (id, plane) in [CHANNEL_TRANSPARENCY, 0, 1, 2].into_iter().zip(&out) {
        let channel = ChannelData::encode(id, Compression::Rle, plane, out_w, out_h, 8, Version::Psb).map_err(PsdImportError::Parse)?;
        admission.charge_retained(channel.data.len() as u64)?;
        channels.push(channel);
    }
    Ok(Some((Rect::from_xywh(left as i32, top as i32, out_w as u32, out_h as u32), channels)))
}

fn is_visible(layer: &ClipLayer) -> bool {
    (layer.visibility & 1) != 0
}

fn is_paper(layer: &ClipLayer) -> bool {
    layer.draw_color_enable != 0 && layer.paper_fill
}

fn tone_posterized(effect_info: &[u8]) -> bool {
    find_effect_payload(effect_info, "EffectTonePosterize")
        .and_then(|mut r| {
            r.u32()?;
            r.u32()
        })
        .is_some_and(|enabled| enabled != 0)
}

fn layer_color_rgb(layer: &ClipLayer) -> ([f32; 3], [f32; 3]) {
    let channel = |v: i64| (v.clamp(0, i64::from(u32::MAX)) as f64 / f64::from(u32::MAX)) as f32;
    if layer.draw_color_enable != 0 && !layer.paper_fill {
        (layer.draw_color_rgb.map(channel), layer.draw_color_sub_rgb.map(channel))
    } else {
        ([0.0; 3], [1.0; 3])
    }
}

fn layer_color(layer: &ClipLayer) -> Option<LayerColor> {
    let byte = |v: i64| (v.clamp(0, i64::from(u32::MAX)) as f64 * 255.0 / f64::from(u32::MAX)).round() as u8;
    (layer.draw_color_enable != 0 && !layer.paper_fill)
        .then(|| LayerColor { main: layer.draw_color_rgb.map(byte), sub: layer.draw_color_sub_rgb.map(byte) })
}

fn clip_opacity(layer: &ClipLayer) -> u8 {
    ((layer.opacity.clamp(0, 256) * 255 + 128) / 256).clamp(0, 255) as u8
}

#[allow(clippy::too_many_arguments)]
fn build_frame_line_record(
    layer: &ClipLayer, panel_extras: &mut Vec<ClipLayerExtra>, meta: &ClipMetadata, index: &ClipIndex, source: &dyn ReadAt,
    version: Version, max_dim: u32, admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<LayerRecord>, PsdImportError> {
    let (rect, channels) = match resolve_and_decode_bitmap(meta, index, source, layer.frame_mipmap, false, false, None, version, max_dim, admission, cancelled)? {
        BitmapLookup::Decoded(bmp) if bmp.width > 0 && bmp.height > 0 => (placed_rect(&bmp, layer.offset_x, layer.offset_y), bmp.channels),
        BitmapLookup::Absent | BitmapLookup::Decoded(_) => return Ok(None),
        BitmapLookup::Uncached | BitmapLookup::Damaged | BitmapLookup::Unreadable => {
            panel_extras.push(ClipLayerExtra::FrameWithoutPixels);
            return Ok(None);
        }
    };
    let mut flags = LayerFlags(0);
    flags.set_hidden(!is_visible(layer));
    Ok(Some(LayerRecord {
        rect, channels, blend_mode: BlendMode::Normal, opacity: clip_opacity(layer), clipping: 0, flags, filler: 0, mask: MaskData::None,
        blending_ranges: BlendingRanges::full(4), name: psd_format::resources::encode_legacy_name(&layer.name),
        blocks: vec![TaggedBlock::new(*b"luni", utf16be_prefixed(&layer.name)), TaggedBlock::new(*b"frgb", Vec::new())],
        extra_trailing: Vec::new(),
    }))
}

#[allow(clippy::too_many_arguments)]
fn build_layer_record(
    layer: &ClipLayer, is_folder: bool, meta: &ClipMetadata, index: &ClipIndex, source: &dyn ReadAt,
    version: Version, max_dim: u32, admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<(LayerRecord, Vec<ClipLayerExtra>), PsdImportError> {
    let parsed_grad = layer.gradation_info.as_deref().and_then(parse_gradation_info);
    let flat_fill = !is_folder && layer.filter_info.is_none() && !is_paper(layer) && matches!(parsed_grad, Some(ParsedGradation::FlatColor(_)));
    let need_pixels = !is_folder && layer.filter_info.is_none() && !is_paper(layer) && !flat_fill;
    let is_vector = meta.vector_data.contains_key(&layer.main_id) || layer.has_vector_fields;
    let mut extras = Vec::new();
    let tone = layer.effect_info.as_deref().and_then(|ei| {
        find_effect_payload(ei, "EffectTone").map(|r| read_tone(r, meta.canvas.dpi, tone_posterized(ei)))
    });
    let live_tone = match tone {
        Some(Tone::Supported(spec))
            if !is_paper(layer) && layer.filter_info.is_none() && (spec.fixed_density.is_none() || flat_fill) =>
        {
            Some(spec)
        }
        _ => None,
    };

    let (mut rect, mut channels, mut has_pixels) = (Rect::default(), blank_channels(), false);
    if need_pixels {
        let pixel_color = if live_tone.is_some() { None } else { layer_color(layer) };
        let decode = |mipmap_id, admission: &mut ClipAdmission| resolve_and_decode_bitmap(meta, index, source, mipmap_id, false, layer.shows_black_only, pixel_color, version, max_dim, admission, cancelled);
        let mut lookup = decode(layer.render_mipmap, admission)?;
        let mut placement = None;
        let unrendered = match &lookup {
            BitmapLookup::Decoded(bmp) => bmp.width == 0 || bmp.height == 0,
            BitmapLookup::Uncached | BitmapLookup::Damaged => true,
            BitmapLookup::Absent | BitmapLookup::Unreadable => false,
        };
        if unrendered && let Some(original) = stored_original(layer, meta, index) {
            lookup = match original {
                StoredOriginal::InPlace => decode(layer.timeline_mipmap, admission)?,
                StoredOriginal::Placed(placed) => {
                    placement = Some(placed);
                    decode(layer.resizable_mipmap, admission)?
                }
                StoredOriginal::Transformed => {
                    extras.push(ClipLayerExtra::TransformedWithoutPixels);
                    BitmapLookup::Absent
                }
            };
        }
        match lookup {
            BitmapLookup::Decoded(bmp) if bmp.width > 0 && bmp.height > 0 => match placement {
                None => {
                    rect = placed_rect(&bmp, layer.offset_x.saturating_add(layer.render_offscr_x), layer.offset_y.saturating_add(layer.render_offscr_y));
                    channels = bmp.channels;
                    has_pixels = true;
                }
                Some(placed) => {
                    let source_size = meta.mipmap_extent(layer.resizable_mipmap).map_or((0, 0), |(_, extent)| extent);
                    match place_original(bmp, source_size, &placed, (layer.offset_x, layer.offset_y), &meta.canvas, max_dim, admission, cancelled)? {
                        Some(placed) => {
                            (rect, channels) = placed;
                            has_pixels = true;
                        }
                        None => extras.push(ClipLayerExtra::TransformedWithoutPixels),
                    }
                }
            },
            BitmapLookup::Uncached if layer.has_text || layer.has_3d || is_vector || matches!(parsed_grad, Some(ParsedGradation::Gradient(..))) => {}
            BitmapLookup::Uncached | BitmapLookup::Damaged => extras.push(ClipLayerExtra::DamagedLayer),
            BitmapLookup::Unreadable => extras.push(ClipLayerExtra::UnreadableLayer),
            BitmapLookup::Absent | BitmapLookup::Decoded(_) => {}
        }
    }

    let mut mask = MaskData::None;
    match resolve_and_decode_bitmap(meta, index, source, layer.mask_mipmap, true, false, None, version, max_dim, admission, cancelled)? {
        BitmapLookup::Decoded(mbmp) => {
            let dx = layer.mask_offset_x.saturating_add(layer.offset_x).saturating_add(layer.mask_offscr_x);
            let dy = layer.mask_offset_y.saturating_add(layer.offset_y).saturating_add(layer.mask_offscr_y);
            let mask_flags = (u8::from((layer.visibility & 2) == 0) << 1) | u8::from((layer.select & 256) == 0);
            mask = MaskData::Mask(LayerMask::new(placed_rect(&mbmp, dx, dy), mbmp.default_color, mask_flags));
            channels.extend(mbmp.channels);
        }
        BitmapLookup::Uncached | BitmapLookup::Damaged | BitmapLookup::Unreadable => extras.push(ClipLayerExtra::DamagedMask),
        BitmapLookup::Absent => {}
    }

    let (mut blend_mode, glow) = map_blend_mode(layer.composite);
    if is_folder && live_tone.is_some() && blend_mode == BlendMode::PassThrough {
        blend_mode = BlendMode::Normal;
    }
    let opacity = if glow || live_tone.is_some() { 255 } else { clip_opacity(layer) };
    let (locked_edit, locked_alpha) = ((layer.lock & 1) != 0, (layer.lock & 16) != 0);
    let mut flags = LayerFlags(0);
    flags.set_hidden(!is_visible(layer));
    flags.set_transparency_protected(locked_alpha);

    let mut blocks = Vec::new();
    if is_folder {
        let kind = if (layer.layer_folder & 16) != 0 { SectionType::ClosedFolder } else { SectionType::OpenFolder };
        let mut lsct = kind.as_u32().to_be_bytes().to_vec();
        lsct.extend_from_slice(b"8BIM");
        lsct.extend_from_slice(&blend_mode.key());
        blocks.push(TaggedBlock::new(*b"lsct", lsct));
    }
    if layer.output_attribute != 0 { extras.push(ClipLayerExtra::Draft); }
    let lspf = (u32::from(locked_edit) << 31) | u32::from(locked_alpha);
    blocks.push(TaggedBlock::new(*b"lspf", lspf.to_be_bytes().to_vec()));
    blocks.push(TaggedBlock::new(*b"luni", utf16be_prefixed(&layer.name)));
    if glow {
        let fill_op = if live_tone.is_some() { 255 } else { clip_opacity(layer) };
        blocks.extend([TaggedBlock::transparency_shapes(false), TaggedBlock::fill_opacity(fill_op)]);
    }
    if layer.use_palette_color != 0 && let Some(rgb) = layer.palette_rgb { blocks.push(palette_color_block(rgb)); }
    if let Some(ei) = layer.effect_info.as_deref() {
        extras.extend(border_effect(ei));
    }
    if let Some(spec) = live_tone {
        let (ink, paper) = layer_color_rgb(layer);
        let density = (layer.opacity.clamp(0, 256) as f32 / 256.0) * 100.0;
        extras.push(ClipLayerExtra::Tone(ClipTone { spec, density, ink, paper }));
    } else if matches!(tone, Some(Tone::Supported(_) | Tone::Unsupported)) {
        extras.push(ClipLayerExtra::ToneEffect);
    }

    if !is_folder {
        if is_paper(layer) {
            let s = 255.0 / f64::from(u32::MAX);
            blocks.push(solid_color_block([layer.draw_color_rgb[0].max(0) as f64 * s, layer.draw_color_rgb[1].max(0) as f64 * s, layer.draw_color_rgb[2].max(0) as f64 * s]));
        } else if let Some(fi) = layer.filter_info.as_deref() {
            add_filter_blocks(&mut blocks, &mut extras, fi);
        } else if layer.gradation_info.is_some() {
            match parsed_grad {
                Some(ParsedGradation::FlatColor(_)) if live_tone.and_then(|t| t.fixed_density).is_some() => {
                    let gray = f64::from(100 - live_tone.unwrap().fixed_density.unwrap()) * 255.0 / 100.0;
                    blocks.push(solid_color_block([gray; 3]));
                }
                Some(ParsedGradation::FlatColor(rgb)) => blocks.push(solid_color_block(rgb)),
                Some(ParsedGradation::Gradient(stops, geom)) => blocks.push(build_gradient_block(&stops, &geom, layer, &meta.canvas)),
                None => blocks.push(TaggedBlock::new(*b"GdFl", Vec::new())),
            }
        } else if layer.has_text {
            blocks.push(TaggedBlock::new(*b"TySh", Vec::new()));
        } else if layer.has_3d {
            if has_pixels {
                blocks.push(TaggedBlock::new(*b"l3d ", Vec::new()));
            } else {
                extras.push(ClipLayerExtra::ThreeDWithoutPixels);
            }
        } else if is_vector {
            if has_pixels {
                blocks.push(TaggedBlock::new(*b"vmsk", Vec::new()));
                blocks.push(TaggedBlock::new(*b"vstk", Vec::new()));
            } else {
                let keys = meta.vector_data.get(&layer.main_id).map_or(&[][..], Vec::as_slice);
                extras.push(match strokes::layer_strokes(keys, &meta.brushes, [layer.offset_x, layer.offset_y], index, source, admission, cancelled)? {
                    Some(strokes) => ClipLayerExtra::Strokes(strokes),
                    None => ClipLayerExtra::VectorWithoutPixels,
                });
            }
        }
    }

    Ok((
        LayerRecord {
            rect, channels, blend_mode, opacity, clipping: u8::from(layer.clip != 0), flags, filler: 0, mask,
            blending_ranges: BlendingRanges::full(4), name: psd_format::resources::encode_legacy_name(&layer.name),
            blocks, extra_trailing: Vec::new(),
        },
        extras,
    ))
}

pub fn canvas_preview_from_sqli(sqli: &[u8], budget: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, PsdImportError> {
    let db = crate::sqlite::open(sqli).ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio SQLite chunk is invalid".into())))?;
    parse_canvas_from_db(&db, &mut ClipAdmission::new(budget), cancelled)?.1.ok_or(PsdImportError::NoMergedImage)
}

pub fn decode_flattened_preview_from_sqli(sqli: Vec<u8>, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let mut admission = ClipAdmission::new(budget);
    let sqli_len = sqli.len() as u64;
    admission.charge_retained(sqli_len)?;
    let (canvas, preview_png) = {
        let db = crate::sqlite::open(&sqli).ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio SQLite chunk is invalid".into())))?;
        parse_canvas_from_db(&db, &mut admission, cancelled)?
    };
    drop(sqli);
    admission.release_retained(sqli_len);
    saved_composite_from_png(preview_png.ok_or(PsdImportError::NoMergedImage)?, canvas.width, canvas.height, limits, cancelled)
}

pub(crate) fn saved_composite_from_png(png: Vec<u8>, width: u32, height: u32, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let mut admission = ClipAdmission::new(budget);
    preflight_header(&rgb_header(width, height, 4), limits)?;
    let png_len = png.len() as u64;
    admission.charge_retained(png_len)?;
    let decoded = decode_preview_source_rgba(&png, limits, admission.remaining(), cancelled);
    drop(png);
    admission.release_retained(png_len);
    let (sw, sh, src_rgba) = decoded?.ok_or(PsdImportError::NoMergedImage)?;

    let out_bytes = (width as u64).checked_mul(height as u64).and_then(|n| n.checked_mul(4))
        .ok_or(PsdImportError::MemoryLimitExceeded { estimated_bytes: u64::MAX, budget_bytes: budget })?;
    let same_size = sw == width && sh == height;
    let row_bytes = u64::from(width) * 4;
    let band_and_tile = (row_bytes + u64::from(TILE_SIZE) * 4) * u64::from(TILE_SIZE);
    let resampled_row = if same_size { 0 } else { row_bytes };
    admission.check_working((src_rgba.len() as u64).saturating_add(out_bytes).saturating_add(band_and_tile).saturating_add(resampled_row))?;
    let max_bytes = usize::try_from(limits.project.asset_bytes.min(budget)).unwrap_or(usize::MAX);
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false,
    };
    let mut builder = SourceBuilder::new([width, height], interpretation, max_bytes).map_err(PsdImportError::DocumentValidation)?;
    let (tw, th) = (width as usize, height as usize);
    if same_size {
        for (y, row) in src_rgba.chunks_exact(tw * 4).enumerate() {
            if y & 63 == 0 { check_cancelled(cancelled)?; }
            builder.push_row(row).map_err(PsdImportError::DocumentValidation)?;
        }
    } else {
        let mut row_buf = try_alloc_zeroed::<u8>(tw * 4, budget)?;
        let (sw_u, max_sy) = (sw as usize, (sh - 1) as usize);
        let (sh_f, tw_f, th_f) = (f64::from(sh), f64::from(width), f64::from(height));
        for y in 0..th {
            if y & 63 == 0 { check_cancelled(cancelled)?; }
            let fy = ((y as f64 + 0.5) * sh_f / th_f - 0.5).clamp(0.0, max_sy as f64);
            let y_tap = (fy.floor() as usize, (fy.floor() as usize + 1).min(max_sy), fy - fy.floor());
            for x in 0..tw {
                let px = sample_bilinear(&src_rgba, sw_u, y_tap, x, tw_f);
                row_buf[x * 4..x * 4 + 4].copy_from_slice(&px);
            }
            builder.push_row(&row_buf).map_err(PsdImportError::DocumentValidation)?;
        }
    }
    let image = builder.finish().map_err(PsdImportError::DocumentValidation)?;
    Ok(SavedComposite { image: Arc::new(image), color: DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }, blend: BlendSpace::Linear })
}
