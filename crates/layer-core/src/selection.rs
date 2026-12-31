//! Selection coverage, validation, and saved selection targets.
use super::*;
use crate::authored::Resource;
use std::sync::OnceLock;

use crate::package::{SELECTION_CHUNK_BYTES, values::{DecodeError, DecodeResult}};

/// Painting changes coverage independently of artwork colors and compositing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionPaintBehavior {
    #[default]
    ColorTransparency,
    BlackWhite,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SelectionMaskProperties {
    pub color: color::RgbColor,
    pub opacity: f32,
}
impl Default for SelectionMaskProperties {
    fn default() -> Self {
        Self {
            color: color::RgbColor::new(color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap(),
            opacity: 0.5,
        }
    }
}
impl SelectionMaskProperties {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.color.validate_working_spaces().is_err()
            || !self.opacity.is_finite()
            || !(0. ..=1.).contains(&self.opacity)
        {
            return Err(DocumentError::InvalidLayerOperation(
                "Invalid selection mask properties",
            ));
        }
        Ok(())
    }
}

/// A paintable selection destination. Artwork and visibility masks have their
/// own targets; a saved mask is never clipped by the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, serde::Serialize, serde::Deserialize)]
pub enum SelectionTarget {
    Current,
    Saved(crate::authored::OccurrenceHandle),
}

impl Document {
    pub fn saved_selection(&self,id:crate::authored::OccurrenceHandle)->Result<Selection,DocumentError> {
        let scene=self.scene();let o=scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        let crate::authored::OccurrenceContent::Selection(handle)=o.content else{return Err(DocumentError::InvalidLayerOperation("Choose a Selection Layer"));};
        let selection=&self.artwork.selections.get(handle).ok_or(DocumentError::MissingTarget(crate::authored::SourceTarget::Selection(handle)))?.selection;
        Ok(selection.translated(crate::offsets::point(scene.target_offset(crate::authored::SourceTarget::Selection(handle)))))
    }
    pub fn selection_edit(&self,target:SelectionTarget,coverage:Selection)->Result<Edit,DocumentError> {
        use crate::authored::*;coverage.validate()?;
        match target {
            SelectionTarget::Current=>{let mut working=self.working.clone();working.selection=Some(coverage);Ok(Edit::Working(working))},
            SelectionTarget::Saved(id)=>{
                self.saved_selection(id)?;if self.is_locked(id){return Err(DocumentError::ProtectedOccurrence(id));}
                let OccurrenceContent::Selection(handle)=self.scene().occurrence(id).unwrap().content else{unreachable!()};
                let offset=self.target_offset(SourceTarget::Selection(handle));
                let mut value=self.artwork.selections.get(handle).unwrap().clone();value.selection=coverage.translated(crate::offsets::point(offset.map(|v| -v)));
                Ok(Edit::SavedSelection(RecordChange::replace(&self.artwork.selections,handle,Some(value))?))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    #[default]
    New,
    Add,
    Subtract,
    Intersect,
}

type SelectionChunks = Arc<[Resource<[u8]>]>;

pub const SELECTION_PAGE_SIZE: u32 = 256;
pub const SELECTION_PAGE_WORDS: usize = (SELECTION_PAGE_SIZE as usize * SELECTION_PAGE_SIZE as usize) / 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagedLayout {
    pub format: u32,
    pub grid: [u32; 2],
    pub pages: Vec<[u32; 2]>,
    pub byte_size: u64,
}

pub fn paged_selection_bytes(grid: [u32; 2], page_count: u32) -> u64 {
    let table = u64::from(grid[0]) * u64::from(grid[1]) * 4;
    (32 + table + u64::from(page_count) * (SELECTION_PAGE_WORDS as u64 * 4))
        .max(36)
        .next_multiple_of(16)
}

#[derive(Clone, Debug)]
pub enum SelectionPageBase {
    Uniform(u8),
    Flat(Arc<SelectionPixels>),
}

impl SelectionPageBase {
    pub fn gpu_format(&self) -> u32 {
        match self {
            Self::Uniform(255) => 4,
            _ => 3,
        }
    }
    fn same_owner(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uniform(a), Self::Uniform(b)) => a == b,
            (Self::Flat(a), Self::Flat(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
    pub fn copy_row_words(&self, extent: [u32; 2], y: u32, col_start: usize, out: &mut [u32]) {
        match self {
            Self::Uniform(0) => out.fill(0),
            Self::Uniform(fill) => {
                let filled = u32::from_ne_bytes([*fill; 4]);
                out.fill(filled);
                let last_col = col_start + out.len() - 1;
                if (last_col + 1) * 4 > extent[0] as usize {
                    out[out.len() - 1] = uniform_fill_word(*fill, extent[0], last_col);
                }
            }
            Self::Flat(flat) => flat.copy_row_words(y, col_start, out),
        }
    }
    pub fn page_bytes_equal(&self, extent: [u32; 2], coord: [u32; 2], words: &[u32]) -> bool {
        let ox = coord[0] * SELECTION_PAGE_SIZE;
        let oy = coord[1] * SELECTION_PAGE_SIZE;
        let valid_w = extent[0].saturating_sub(ox).min(SELECTION_PAGE_SIZE);
        let valid_h = extent[1].saturating_sub(oy).min(SELECTION_PAGE_SIZE);
        let valid_cols = valid_w.div_ceil(4) as usize;
        if valid_cols == 0 || valid_h == 0 { return true; }
        let col0 = (coord[0] * 64) as usize;
        let last_mask = row_valid_mask(extent[0], col0 + valid_cols - 1);
        let mut row = [0u32; 64];
        for ly in 0..valid_h {
            self.copy_row_words(extent, oy + ly, col0, &mut row[..valid_cols]);
            let page_row = &words[ly as usize * 64..ly as usize * 64 + valid_cols];
            if page_row[..valid_cols - 1] != row[..valid_cols - 1]
                || (page_row[valid_cols - 1] & last_mask) != (row[valid_cols - 1] & last_mask)
            {
                return false;
            }
        }
        true
    }
}

pub fn paged_layout_for(
    extent: [u32; 2],
    base: &SelectionPageBase,
    coords: impl IntoIterator<Item = [u32; 2]>,
) -> PagedLayout {
    let grid = [
        extent[0].div_ceil(SELECTION_PAGE_SIZE),
        extent[1].div_ceil(SELECTION_PAGE_SIZE),
    ];
    let format = base.gpu_format();
    let mut set: std::collections::BTreeSet<[u32; 2]> = coords.into_iter().collect();
    match base {
        SelectionPageBase::Uniform(0 | 255) => {}
        SelectionPageBase::Uniform(_) => {
            for py in 0..grid[1] {
                for px in 0..grid[0] {
                    set.insert([px, py]);
                }
            }
        }
        SelectionPageBase::Flat(flat) => {
            let page_bounds = flat.flat_page_bounds();
            for py in 0..grid[1] {
                for px in 0..grid[0] {
                    let b = page_bounds[(py * grid[0] + px) as usize];
                    if b[0] < b[2] && b[1] < b[3] {
                        set.insert([px, py]);
                    }
                }
            }
        }
    }
    let ordered: Vec<[u32; 2]> = set.into_iter().collect();
    let byte_size = paged_selection_bytes(grid, ordered.len() as u32);
    PagedLayout { format, grid, pages: ordered, byte_size }
}

fn row_valid_mask(width: u32, col: usize) -> u32 {
    let x0 = (col * 4) as u32;
    if x0 >= width { return 0; }
    let valid = (width - x0).min(4);
    if valid == 4 { u32::MAX } else { (1u32 << (valid * 8)) - 1 }
}

fn scan_byte_words_bounds(extent: [u32; 2], words: &[u32]) -> ([u32; 4], Vec<[u32; 4]>) {
    let stride = extent[0].div_ceil(4) as usize;
    let pw = extent[0].div_ceil(SELECTION_PAGE_SIZE);
    let ph = extent[1].div_ceil(SELECTION_PAGE_SIZE);
    let mut pages = vec![[u32::MAX, u32::MAX, 0u32, 0u32]; (pw * ph) as usize];
    let mut overall = [u32::MAX, u32::MAX, 0u32, 0u32];
    for y in 0..extent[1] {
        let py = y / SELECTION_PAGE_SIZE;
        let row = &words[y as usize * stride..(y as usize + 1) * stride];
        for (col, &w) in row.iter().enumerate() {
            if w == 0 { continue; }
            let x = col as u32 * 4;
            let x0 = x + w.trailing_zeros() / 8;
            let x1 = (x + 4 - w.leading_zeros() / 8).min(extent[0]);
            overall[0] = overall[0].min(x0);
            overall[2] = overall[2].max(x1);
            overall[1] = overall[1].min(y);
            overall[3] = (y + 1).max(overall[3]);
            let p = &mut pages[(py * pw + (col / 64) as u32) as usize];
            p[0] = p[0].min(x0);
            p[2] = p[2].max(x1);
            p[1] = p[1].min(y);
            p[3] = (y + 1).max(p[3]);
        }
    }
    for p in &mut pages {
        if p[0] == u32::MAX { *p = [0; 4]; }
    }
    if overall[0] == u32::MAX { overall = [0; 4]; }
    (overall, pages)
}

pub type SelectionPages = std::collections::BTreeMap<[u32; 2], (Arc<[u32]>, [u32; 4])>;

#[derive(Clone, Debug)]
enum CoverageStorage {
    Flat {
        words: Resource<[u32]>,
        exact_bounds: Arc<OnceLock<[u32; 4]>>,
        page_bounds: Arc<OnceLock<Arc<[[u32; 4]]>>>,
    },
    Paged {
        base: SelectionPageBase,
        pages: SelectionPages,
        id: crate::raster::ContentName,
        flat: Arc<OnceLock<Resource<[u32]>>>,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SelectionPixelsWire {
    byte_coverage: bool,
    extent: [u32; 2],
    bounds: [u32; 4],
    words: Resource<[u32]>,
}

/// Immutable coverage survives subsequent edits, undo and renderer recreation.
/// Nibble masks pack eight 0..4 coverage samples per word; refined masks pack
/// four 0..255 coverage bytes. Rows pad their final word with zero coverage.
/// Pixels are produced by the GPU; this type validates and retains their data.
#[derive(Clone, Debug)]
pub struct SelectionPixels {
    /// Feathered selections retain full 8-bit coverage, four pixels per word.
    byte_coverage: bool,
    extent: [u32; 2],
    bounds: [u32; 4],
    storage: CoverageStorage,
    package_chunks: Arc<OnceLock<SelectionChunks>>,
    package_chunk_ids: Arc<OnceLock<Arc<[crate::authored::PortableId]>>>,
    words_validated: Arc<OnceLock<()>>,
    package_validated: Arc<OnceLock<()>>,
}
impl serde::Serialize for SelectionPixels {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SelectionPixelsWire {
            byte_coverage: self.byte_coverage,
            extent: self.extent,
            bounds: self.bounds,
            words: self.words_resource().clone(),
        }
        .serialize(serializer)
    }
}
impl<'de> serde::Deserialize<'de> for SelectionPixels {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = SelectionPixelsWire::deserialize(deserializer)?;
        Ok(Self {
            byte_coverage: wire.byte_coverage,
            extent: wire.extent,
            bounds: wire.bounds,
            storage: CoverageStorage::Flat {
                words: wire.words,
                exact_bounds: Arc::default(),
                page_bounds: Arc::default(),
            },
            package_chunks: Arc::default(),
            package_chunk_ids: Arc::default(),
            words_validated: Arc::default(),
            package_validated: Arc::default(),
        })
    }
}
impl PartialEq for SelectionPixels {
    fn eq(&self, other: &Self) -> bool {
        if self.byte_coverage != other.byte_coverage || self.extent != other.extent || self.bounds != other.bounds {
            return false;
        }
        match (&self.storage, &other.storage) {
            (CoverageStorage::Flat { words: a, .. }, CoverageStorage::Flat { words: b, .. }) => a == b,
            (CoverageStorage::Paged { id: a, .. }, CoverageStorage::Paged { id: b, .. }) if a == b => true,
            (
                CoverageStorage::Paged { base: ba, pages: pa, .. },
                CoverageStorage::Paged { base: bb, pages: pb, .. },
            ) if ba.same_owner(bb) => {
                let coords: std::collections::BTreeSet<[u32; 2]> =
                    pa.keys().chain(pb.keys()).copied().collect();
                for coord in coords {
                    match (pa.get(&coord), pb.get(&coord)) {
                        (Some((wa, _)), Some((wb, _))) => {
                            if Arc::ptr_eq(wa, wb) { continue; }
                            if !page_words_equal(self.extent, coord, wa, wb) { return false; }
                        }
                        (Some((wa, _)), None) => {
                            if !bb.page_bytes_equal(self.extent, coord, wa) { return false; }
                        }
                        (None, Some((wb, _))) => {
                            if !ba.page_bytes_equal(self.extent, coord, wb) { return false; }
                        }
                        (None, None) => unreachable!(),
                    }
                }
                true
            }
            (CoverageStorage::Paged { base: SelectionPageBase::Flat(bf), pages, .. }, CoverageStorage::Flat { words: other_words, .. })
                if matches!(&bf.storage, CoverageStorage::Flat { words: bw, .. } if Arc::ptr_eq(bw.storage(), other_words.storage())) =>
            {
                pages.iter().all(|(&coord, (words, _))| SelectionPageBase::Flat(bf.clone()).page_bytes_equal(self.extent, coord, words))
            }
            (CoverageStorage::Flat { words: self_words, .. }, CoverageStorage::Paged { base: SelectionPageBase::Flat(bf), pages, .. })
                if matches!(&bf.storage, CoverageStorage::Flat { words: bw, .. } if Arc::ptr_eq(bw.storage(), self_words.storage())) =>
            {
                pages.iter().all(|(&coord, (words, _))| SelectionPageBase::Flat(bf.clone()).page_bytes_equal(other.extent, coord, words))
            }
            _ => {
                let stride = self.stride();
                let mut a_row = vec![0u32; stride];
                let mut b_row = vec![0u32; stride];
                for y in 0..self.extent[1] {
                    self.copy_row_words(y, 0, &mut a_row);
                    other.copy_row_words(y, 0, &mut b_row);
                    if a_row != b_row {
                        return false;
                    }
                }
                true
            }
        }
    }
}
impl Eq for SelectionPixels {}
fn page_words_equal(extent: [u32; 2], coord: [u32; 2], a: &[u32], b: &[u32]) -> bool {
    let ox = coord[0] * SELECTION_PAGE_SIZE;
    let oy = coord[1] * SELECTION_PAGE_SIZE;
    let valid_w = extent[0].saturating_sub(ox).min(SELECTION_PAGE_SIZE);
    let valid_h = extent[1].saturating_sub(oy).min(SELECTION_PAGE_SIZE);
    let valid_cols = valid_w.div_ceil(4) as usize;
    if valid_cols == 0 || valid_h == 0 { return true; }
    let last_mask = row_valid_mask(extent[0], (coord[0] * 64) as usize + valid_cols - 1);
    for ly in 0..valid_h as usize {
        let ra = &a[ly * 64..ly * 64 + valid_cols];
        let rb = &b[ly * 64..ly * 64 + valid_cols];
        if ra[..valid_cols - 1] != rb[..valid_cols - 1]
            || (ra[valid_cols - 1] & last_mask) != (rb[valid_cols - 1] & last_mask)
        {
            return false;
        }
    }
    true
}
fn union_bounds(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    if a[0] >= a[2] || a[1] >= a[3] { return b; }
    if b[0] >= b[2] || b[1] >= b[3] { return a; }
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}
fn uniform_fill_word(fill: u8, width: u32, col: usize) -> u32 {
    if fill == 0 { return 0; }
    let mask = row_valid_mask(width, col);
    if mask == 0 { return 0; }
    u32::from_ne_bytes([fill; 4]) & mask
}
fn absent_page_bounds(extent: [u32; 2], pages: &SelectionPages) -> [u32; 4] {
    let pw = extent[0].div_ceil(SELECTION_PAGE_SIZE);
    let ph = extent[1].div_ceil(SELECTION_PAGE_SIZE);
    if (pages.len() as u64) >= u64::from(pw) * u64::from(ph) {
        return [0; 4];
    }
    let absent_x = |px: u32| (0..ph).any(|py| !pages.contains_key(&[px, py]));
    let absent_y = |py: u32| (0..pw).any(|px| !pages.contains_key(&[px, py]));
    let x0 = (0..pw).find(|&px| absent_x(px)).unwrap() * SELECTION_PAGE_SIZE;
    let x1 = (((0..pw).rev().find(|&px| absent_x(px)).unwrap() + 1) * SELECTION_PAGE_SIZE).min(extent[0]);
    let y0 = (0..ph).find(|&py| absent_y(py)).unwrap() * SELECTION_PAGE_SIZE;
    let y1 = (((0..ph).rev().find(|&py| absent_y(py)).unwrap() + 1) * SELECTION_PAGE_SIZE).min(extent[1]);
    [x0, y0, x1, y1]
}
fn paged_bounds(
    extent: [u32; 2],
    base: &SelectionPageBase,
    pages: &SelectionPages,
) -> [u32; 4] {
    match base {
        SelectionPageBase::Uniform(0) => pages
            .values()
            .fold([0u32; 4], |acc, &(_, pb)| union_bounds(acc, pb)),
        SelectionPageBase::Uniform(_) => {
            let pages_union = pages
                .values()
                .fold([0u32; 4], |acc, &(_, pb)| union_bounds(acc, pb));
            union_bounds(pages_union, absent_page_bounds(extent, pages))
        }
        SelectionPageBase::Flat(flat) => {
            let pw = extent[0].div_ceil(SELECTION_PAGE_SIZE);
            let ph = extent[1].div_ceil(SELECTION_PAGE_SIZE);
            let base_bounds = flat.flat_page_bounds();
            let mut bounds = [0u32; 4];
            for py in 0..ph {
                for px in 0..pw {
                    let pb = pages
                        .get(&[px, py])
                        .map_or(base_bounds[(py * pw + px) as usize], |(_, b)| *b);
                    bounds = union_bounds(bounds, pb);
                }
            }
            bounds
        }
    }
}
pub(crate) struct PackageWindow { pub stride: usize, pub rows: std::ops::Range<usize>, pub columns: std::ops::Range<usize> }
impl PackageWindow {
    pub(crate) fn new(extent: [u32; 2], [x0, y0, x1, y1]: [u32; 4], byte_coverage: bool) -> Self {
        let per_word = if byte_coverage { 4 } else { 8 };
        let columns = if x0 < x1 && y0 < y1 { (x0 / per_word) as usize..x1.div_ceil(per_word) as usize } else { 0..0 };
        Self { stride: extent[0].div_ceil(per_word) as usize, rows: if columns.is_empty() { 0..0 } else { y0 as usize..y1 as usize }, columns }
    }
    pub(crate) fn words(&self) -> usize { self.rows.len() * self.columns.len() }
    pub(crate) fn chunks(&self) -> usize { (self.words() * 4).div_ceil(SELECTION_CHUNK_BYTES) }
    fn read_rows(&self, chunks: &[Resource<[u8]>], mut read: impl FnMut(usize, usize, &[[u8; 4]]) -> DecodeResult<()>) -> DecodeResult<()> {
        let mut remaining = self.words();
        let (mut y, mut x) = (self.rows.start, self.columns.start);
        let mut decoded = vec![0; SELECTION_CHUNK_BYTES];
        for chunk in chunks {
            if chunk.len() > lz4_flex::block::get_maximum_output_size(SELECTION_CHUNK_BYTES) {
                return Err("Oversized selection chunk".into());
            }
            let length = lz4_flex::block::decompress_into(chunk, &mut decoded).map_err(|e| e.to_string())?;
            if length != SELECTION_CHUNK_BYTES { return Err("Invalid selection chunk length".into()); }
            let used = remaining.min(SELECTION_CHUNK_BYTES / 4) * 4;
            if decoded[used..].iter().any(|v| *v != 0) { return Err("Nonzero selection chunk padding".into()); }
            let mut words = decoded[..used].as_chunks::<4>().0;
            while !words.is_empty() {
                let (row, rest) = words.split_at(words.len().min(self.columns.end - x));
                read(y, x, row)?;
                words = rest;
                x += row.len();
                if x == self.columns.end { (y, x) = (y + 1, self.columns.start); }
            }
            remaining -= used / 4;
        }
        Ok(())
    }
    fn read_pages(&self, chunks: &[Resource<[u8]>], mut keep: impl FnMut(&[u32]) -> DecodeResult<Arc<[u32]>>) -> DecodeResult<SelectionPages> {
        const SIDE: usize = SELECTION_PAGE_SIZE as usize;
        const COLUMNS: usize = SIDE / 4;
        let across = self.columns.start / COLUMNS..self.columns.end.div_ceil(COLUMNS);
        let mut band = vec![0u32; across.len() * SELECTION_PAGE_WORDS];
        let mut pages = SelectionPages::new();
        self.read_rows(chunks, |y, start, row| {
            let (mut x, mut row) = (start, row);
            while !row.is_empty() {
                let (part, rest) = row.split_at(row.len().min(COLUMNS - x % COLUMNS));
                let at = (x / COLUMNS - across.start) * SELECTION_PAGE_WORDS + y % SIDE * COLUMNS + x % COLUMNS;
                for (word, bytes) in band[at..].iter_mut().zip(part) { *word = u32::from_le_bytes(*bytes); }
                x += part.len();
                row = rest;
            }
            if x == self.columns.end && (y + 1 == self.rows.end || (y + 1) % SIDE == 0) {
                for (page, words) in across.clone().zip(band.as_chunks_mut::<SELECTION_PAGE_WORDS>().0) {
                    let ([x0, y0, x1, y1], _) = scan_byte_words_bounds([SELECTION_PAGE_SIZE; 2], words);
                    if x0 == x1 { continue; }
                    let coord = [page as u32, (y / SIDE) as u32];
                    let [ox, oy] = coord.map(|page| page * SELECTION_PAGE_SIZE);
                    pages.insert(coord, (keep(words)?, [ox + x0, oy + y0, ox + x1, oy + y1]));
                    words.fill(0);
                }
            }
            Ok(())
        })?;
        Ok(pages)
    }
}
impl SelectionPixels {
    pub fn new(
        extent: [u32; 2],
        bounds: [u32; 4],
        words: impl Into<Arc<[u32]>>,
    ) -> Result<Self, DocumentError> {
        Self::with_coverage(extent, bounds, words.into(), false)
    }
    pub fn bytes(
        extent: [u32; 2],
        bounds: [u32; 4],
        words: impl Into<Arc<[u32]>>,
    ) -> Result<Self, DocumentError> {
        Self::with_coverage(extent, bounds, words.into(), true)
    }
    pub fn bytes_from_words(
        extent: [u32; 2],
        words: impl Into<Arc<[u32]>>,
    ) -> Result<Self, DocumentError> {
        let words: Arc<[u32]> = words.into();
        let expected = u64::from(extent[0].div_ceil(4)) * u64::from(extent[1]);
        if extent.contains(&0) || words.len() as u64 != expected {
            return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
        }
        let (bounds, pages) = scan_byte_words_bounds(extent, &words);
        Ok(Self {
            extent,
            bounds,
            storage: CoverageStorage::Flat {
                words: words.into(),
                exact_bounds: Arc::new(OnceLock::from(bounds)),
                page_bounds: Arc::new(OnceLock::from(Arc::<[[u32; 4]]>::from(pages))),
            },
            byte_coverage: true,
            package_chunks: Arc::default(),
            package_chunk_ids: Arc::default(),
            words_validated: Arc::new(OnceLock::from(())),
            package_validated: Arc::default(),
        })
    }
    pub fn from_pages(
        extent: [u32; 2],
        base: SelectionPageBase,
        pages: SelectionPages,
    ) -> Result<Self, DocumentError> {
        if extent.contains(&0) {
            return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
        }
        let pw = extent[0].div_ceil(SELECTION_PAGE_SIZE);
        let ph = extent[1].div_ceil(SELECTION_PAGE_SIZE);
        let base = match base {
            SelectionPageBase::Uniform(fill) => SelectionPageBase::Uniform(fill),
            SelectionPageBase::Flat(flat) => {
                flat.validate()?;
                if !flat.byte_coverage || flat.is_paged() || flat.extent != extent {
                    return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
                }
                SelectionPageBase::Flat(flat)
            }
        };
        for (&[px, py], (words, page_bounds)) in &pages {
            let [bx0, by0, bx1, by1] = *page_bounds;
            if px >= pw || py >= ph || words.len() != SELECTION_PAGE_WORDS
                || bx0 > bx1 || by0 > by1 || bx1 > extent[0] || by1 > extent[1]
            {
                return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
            }
        }
        Ok(Self::paged(extent, paged_bounds(extent, &base, &pages), base, pages))
    }
    fn paged(extent: [u32; 2], bounds: [u32; 4], base: SelectionPageBase, pages: SelectionPages) -> Self {
        Self {
            byte_coverage: true,
            extent,
            bounds,
            storage: CoverageStorage::Paged {
                base,
                pages,
                id: crate::raster::ContentName::fresh(),
                flat: Arc::default(),
            },
            package_chunks: Arc::default(),
            package_chunk_ids: Arc::default(),
            words_validated: Arc::new(OnceLock::from(())),
            package_validated: Arc::default(),
        }
    }
    fn with_coverage(
        extent: [u32; 2],
        bounds: [u32; 4],
        words: Arc<[u32]>,
        byte_coverage: bool,
    ) -> Result<Self, DocumentError> {
        let value = Self {
            extent,
            bounds,
            storage: CoverageStorage::Flat {
                words: words.into(),
                exact_bounds: Arc::default(),
                page_bounds: Arc::default(),
            },
            byte_coverage,
            package_chunks: Arc::default(),
            package_chunk_ids: Arc::default(),
            words_validated: Arc::default(),
            package_validated: Arc::default(),
        };
        value.validate()?;
        Ok(value)
    }
    pub(crate) fn flat_page_bounds(&self) -> &[[u32; 4]] {
        let CoverageStorage::Flat { words, exact_bounds, page_bounds } = &self.storage else {
            unreachable!("flat_page_bounds only applies to flat byte coverage");
        };
        page_bounds.get_or_init(|| {
            let (overall, pages) = scan_byte_words_bounds(self.extent, words);
            let _ = exact_bounds.set(overall);
            Arc::<[[u32; 4]]>::from(pages)
        })
    }
    fn stride(&self) -> usize {
        self.extent[0].div_ceil(self.pixels_per_word()) as usize
    }
    pub fn complement_page_words(extent: [u32; 2], coord: [u32; 2], words: &[u32]) -> (Arc<[u32]>, [u32; 4]) {
        let ox = coord[0] * SELECTION_PAGE_SIZE;
        let oy = coord[1] * SELECTION_PAGE_SIZE;
        let valid_w = extent[0].saturating_sub(ox).min(SELECTION_PAGE_SIZE);
        let valid_h = extent[1].saturating_sub(oy).min(SELECTION_PAGE_SIZE);
        let valid_cols = valid_w.div_ceil(4) as usize;
        let col0 = (coord[0] * 64) as usize;
        let mut out = vec![0u32; SELECTION_PAGE_WORDS];
        let mut bounds = [u32::MAX, u32::MAX, 0, 0];
        for ly in 0..valid_h {
            let row_off = ly as usize * 64;
            for c in 0..valid_cols {
                let mask = row_valid_mask(extent[0], col0 + c);
                let w = (!words[row_off + c]) & mask;
                out[row_off + c] = w;
                if w != 0 {
                    let x = ox + c as u32 * 4;
                    bounds[0] = bounds[0].min(x + w.trailing_zeros() / 8);
                    bounds[2] = bounds[2].max(x + 4 - w.leading_zeros() / 8);
                    bounds[1] = bounds[1].min(oy + ly);
                    bounds[3] = (oy + ly + 1).max(bounds[3]);
                }
            }
        }
        let page_bounds = if bounds[0] == u32::MAX { [0; 4] } else { bounds };
        (Arc::from(out), page_bounds)
    }
    fn materialize_flat(&self) -> Resource<[u32]> {
        let stride = self.stride();
        let mut out = vec![0u32; stride * self.extent[1] as usize];
        for y in 0..self.extent[1] {
            self.copy_row_words(y, 0, &mut out[y as usize * stride..(y as usize + 1) * stride]);
        }
        Arc::<[u32]>::from(out).into()
    }
    fn words_resource(&self) -> &Resource<[u32]> {
        match &self.storage {
            CoverageStorage::Flat { words, .. } => words,
            CoverageStorage::Paged { flat, .. } => flat.get_or_init(|| self.materialize_flat()),
        }
    }
    pub fn is_paged(&self) -> bool {
        matches!(self.storage, CoverageStorage::Paged { .. })
    }
    pub fn paged_parts(&self) -> Option<(&SelectionPageBase, &SelectionPages)> {
        match &self.storage {
            CoverageStorage::Paged { base, pages, .. } => Some((base, pages)),
            CoverageStorage::Flat { .. } => None,
        }
    }
    pub fn paged_layout(&self) -> Option<PagedLayout> {
        let CoverageStorage::Paged { base, pages, .. } = &self.storage else { return None; };
        Some(paged_layout_for(self.extent, base, pages.keys().copied()))
    }
    pub fn gpu_format(&self) -> u32 {
        match &self.storage {
            CoverageStorage::Flat { .. } => self.coverage_format(),
            CoverageStorage::Paged { base, .. } => base.gpu_format(),
        }
    }
    pub fn gpu_buffer_bytes(&self) -> u64 {
        match &self.storage {
            CoverageStorage::Flat { words, .. } => (32 + words.len() as u64 * 4).max(36).next_multiple_of(16),
            CoverageStorage::Paged { .. } => self.paged_layout().unwrap().byte_size,
        }
    }
    pub fn resident_bytes(&self) -> usize {
        match &self.storage {
            CoverageStorage::Flat { words, .. } => words.len().saturating_mul(4),
            CoverageStorage::Paged { base, pages, flat, .. } => {
                let base_bytes = match base {
                    SelectionPageBase::Uniform(_) => 0,
                    SelectionPageBase::Flat(p) => p.resident_bytes(),
                };
                let flat_bytes = flat.get().map_or(0, |w| w.len().saturating_mul(4));
                base_bytes
                    .saturating_add(pages.len().saturating_mul(SELECTION_PAGE_WORDS * 4))
                    .saturating_add(flat_bytes)
            }
        }
    }
    pub(crate) fn history_owners(&self, visit: &mut impl FnMut(usize, usize)) {
        match &self.storage {
            CoverageStorage::Flat { words, .. } => visit(words.as_ptr() as usize, words.len().saturating_mul(4)),
            CoverageStorage::Paged { base, pages, flat, .. } => {
                if let SelectionPageBase::Flat(p) = base {
                    p.history_owners(visit);
                }
                for (page, _) in pages.values() {
                    visit(page.as_ptr() as usize, page.len().saturating_mul(4));
                }
                if let Some(words) = flat.get() {
                    visit(words.as_ptr() as usize, words.len().saturating_mul(4));
                }
            }
        }
    }
    pub fn word_at(&self, y: u32, col: usize) -> u32 {
        match &self.storage {
            CoverageStorage::Flat { words, .. } => words[y as usize * self.stride() + col],
            CoverageStorage::Paged { base, pages, flat, .. } => {
                if let Some(words) = flat.get() {
                    return words[y as usize * self.stride() + col];
                }
                let coord = [(col / 64) as u32, y / SELECTION_PAGE_SIZE];
                if let Some((page, _)) = pages.get(&coord) {
                    page[(y % SELECTION_PAGE_SIZE) as usize * 64 + col % 64]
                } else {
                    let mut word = [0u32; 1];
                    base.copy_row_words(self.extent, y, col, &mut word);
                    word[0]
                }
            }
        }
    }
    pub fn copy_row_words(&self, y: u32, col_start: usize, out: &mut [u32]) {
        if out.is_empty() { return; }
        match &self.storage {
            CoverageStorage::Flat { words, .. } => {
                let at = y as usize * self.stride() + col_start;
                out.copy_from_slice(&words[at..at + out.len()]);
            }
            CoverageStorage::Paged { base, pages, flat, .. } => {
                if let Some(words) = flat.get() {
                    let at = y as usize * self.stride() + col_start;
                    out.copy_from_slice(&words[at..at + out.len()]);
                    return;
                }
                let py = y / SELECTION_PAGE_SIZE;
                let row_off = (y % SELECTION_PAGE_SIZE) as usize * 64;
                let mut done = 0usize;
                while done < out.len() {
                    let col = col_start + done;
                    let px = (col / 64) as u32;
                    let in_page = col % 64;
                    let take = (64 - in_page).min(out.len() - done);
                    let dst = &mut out[done..done + take];
                    if let Some((page, _)) = pages.get(&[px, py]) {
                        dst.copy_from_slice(&page[row_off + in_page..row_off + in_page + take]);
                    } else {
                        base.copy_row_words(self.extent, y, col, dst);
                    }
                    done += take;
                }
            }
        }
    }
    pub(crate) fn validate(&self) -> Result<(), DocumentError> {
        let [w, h] = self.extent;
        let [x0, y0, x1, y1] = self.bounds;
        if w == 0 || h == 0 || x0 > x1 || y0 > y1 || x1 > w || y1 > h {
            return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
        }
        match &self.storage {
            CoverageStorage::Flat { words, .. } => {
                if u64::from(w.div_ceil(self.pixels_per_word())) * u64::from(h) != words.len() as u64
                    || (!self.byte_coverage && self.words_validated.get().is_none() && words.iter().any(|v| v & 0x88888888 != 0 || ((v >> 2) & (v | (v >> 1)) & 0x11111111) != 0))
                {
                    return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
                }
            }
            CoverageStorage::Paged { base, pages, .. } => {
                let pw = w.div_ceil(SELECTION_PAGE_SIZE);
                let ph = h.div_ceil(SELECTION_PAGE_SIZE);
                if !self.byte_coverage || pages.iter().any(|(&[px, py], (words, _))| px >= pw || py >= ph || words.len() != SELECTION_PAGE_WORDS) {
                    return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
                }
                if let SelectionPageBase::Flat(flat) = base {
                    flat.validate()?;
                    if !flat.byte_coverage || flat.is_paged() || flat.extent != self.extent {
                        return Err(DocumentError::InvalidLayerOperation("Invalid selection coverage"));
                    }
                }
            }
        }
        self.words_validated.get_or_init(|| ());
        Ok(())
    }
    pub(crate) fn validate_package(&self) -> Result<(), String> {
        if self.package_validated.get().is_some() { return Ok(()); }
        self.validate().map_err(|e| e.to_string())?;
        if self.extent.iter().any(|v| *v > crate::MAX_EXTENT) { return Err("Oversized selection coverage".into()); }
        let count = self.pixels_per_word();
        let bits = 32 / count;
        let stride = self.stride();
        let [x0, y0, x1, y1] = self.bounds;
        match &self.storage {
            CoverageStorage::Flat { words, .. } => {
                for (y, row) in words.chunks_exact(stride).enumerate() {
                    for (i, word) in row.iter().enumerate() {
                        let start = i as u32 * count;
                        let lo = x0.saturating_sub(start).min(count) * bits;
                        let hi = x1.saturating_sub(start).min(count) * bits;
                        let mask = if y >= y0 as usize && y < y1 as usize && lo < hi {
                            ((u64::from(u32::MAX) >> (32 - (hi - lo))) << lo) as u32
                        } else { 0 };
                        if word & !mask != 0 {
                            return Err("Selection bounds omit coverage or row padding is nonzero".into());
                        }
                    }
                }
            }
            CoverageStorage::Paged { base, pages, .. } => {
                if let SelectionPageBase::Flat(p) = base {
                    p.validate_package()?;
                }
                for (&[px, py], (page, _)) in pages {
                    let ox = px * SELECTION_PAGE_SIZE;
                    let oy = py * SELECTION_PAGE_SIZE;
                    for ly in 0..SELECTION_PAGE_SIZE {
                        let y = oy + ly;
                        for col in 0..64u32 {
                            let start = ox + col * 4;
                            let word = page[ly as usize * 64 + col as usize];
                            if word == 0 { continue; }
                            let mask = if y < self.extent[1] && y >= y0 && y < y1 && start < self.extent[0] {
                                let lo = x0.saturating_sub(start).min(4) * 8;
                                let hi = x1.min(self.extent[0]).saturating_sub(start).min(4) * 8;
                                if lo < hi { ((u64::from(u32::MAX) >> (32 - (hi - lo))) << lo) as u32 } else { 0 }
                            } else { 0 };
                            if word & !mask != 0 {
                                return Err("Selection bounds omit coverage or row padding is nonzero".into());
                            }
                        }
                    }
                }
            }
        }
        self.package_validated.get_or_init(|| ());
        Ok(())
    }
    pub(crate) fn package_chunks(&self) -> Result<&[Resource<[u8]>], String> {
        if let Some(chunks) = self.package_chunks.get() { return Ok(chunks); }
        self.validate_package()?;
        Ok(self.package_chunks.get_or_init(|| {
            let ids = self.transfer_chunk_ids();
            let window = PackageWindow::new(self.extent, self.bounds, self.byte_coverage);
            let width = window.columns.len();
            let mut words = vec![0u32; window.words()];
            for (row_idx, y) in window.rows.clone().enumerate() {
                self.copy_row_words(y as u32, window.columns.start, &mut words[row_idx * width..(row_idx + 1) * width]);
            }
            words.chunks(SELECTION_CHUNK_BYTES / 4).enumerate().map(|(index, words)| {
                let mut bytes = vec![0; SELECTION_CHUNK_BYTES];
                for (word, dest) in words.iter().zip(bytes.as_chunks_mut::<4>().0) {
                    dest.copy_from_slice(&word.to_le_bytes());
                }
                Resource::with_id(ids[index], lz4_flex::block::compress(&bytes).into())
            }).collect::<Vec<_>>().into()
        }))
    }
    pub(crate) fn from_package_chunks(
        extent: [u32; 2], bounds: [u32; 4], byte_coverage: bool, chunks: Vec<Resource<[u8]>>,
        keep_page: impl FnMut(&[u32]) -> DecodeResult<Arc<[u32]>>,
    ) -> DecodeResult<Self> {
        let [x0, y0, x1, y1] = bounds;
        if extent.contains(&0) || extent.iter().any(|v| *v > crate::MAX_EXTENT)
            || x0 > x1 || y0 > y1 || x1 > extent[0] || y1 > extent[1] {
            return Err("Invalid selection chunk index".into());
        }
        let window = PackageWindow::new(extent, bounds, byte_coverage);
        if window.chunks() != chunks.len() { return Err("Invalid selection chunk index".into()); }
        let value = if byte_coverage {
            Self::paged(extent, bounds, SelectionPageBase::Uniform(0), window.read_pages(&chunks, keep_page)?)
        } else {
            let count = usize::try_from(window.stride as u64 * u64::from(extent[1])).map_err(|_| "Oversized selection coverage")?;
            let mut words = Vec::new();
            words.try_reserve_exact(count).map_err(|_| DecodeError::MemoryBudgetExceeded)?;
            words.resize(count, 0);
            window.read_rows(&chunks, |y, x, row| {
                for (word, bytes) in words[y * window.stride + x..].iter_mut().zip(row) { *word = u32::from_le_bytes(*bytes); }
                Ok(())
            })?;
            Self::with_coverage(extent, bounds, words.into(), byte_coverage).map_err(|e| e.to_string())?
        };
        value.validate_package()?;
        value.package_chunks.set(chunks.into()).map_err(|_| "Selection chunk cache already initialized")?;
        Ok(value)
    }
    pub(crate) fn transfer_words(&self) -> &Arc<[u32]> { self.words_resource().storage() }
    pub(crate) fn same_chunk_words(&self, other: &Self, index: usize) -> bool {
        if self.extent != other.extent || self.bounds != other.bounds || self.byte_coverage != other.byte_coverage {
            return false;
        }
        match (&self.storage, &other.storage) {
            (CoverageStorage::Flat { words: a, .. }, CoverageStorage::Flat { words: b, .. }) if Arc::ptr_eq(a.storage(), b.storage()) => return true,
            (CoverageStorage::Paged { id: a, .. }, CoverageStorage::Paged { id: b, .. }) if a == b => return true,
            _ => {}
        }
        let window = PackageWindow::new(self.extent, self.bounds, self.byte_coverage);
        let width = window.columns.len();
        if width == 0 { return true; }
        let chunk_words = SELECTION_CHUNK_BYTES / 4;
        let offset = index.saturating_mul(chunk_words);
        let mut remaining = window.words().saturating_sub(offset).min(chunk_words);
        let mut row = window.rows.start + offset / width;
        let mut col = offset % width;
        let mut a_buf = vec![0u32; width];
        let mut b_buf = vec![0u32; width];
        while remaining > 0 {
            let take = (width - col).min(remaining);
            self.copy_row_words(row as u32, window.columns.start + col, &mut a_buf[..take]);
            other.copy_row_words(row as u32, window.columns.start + col, &mut b_buf[..take]);
            if a_buf[..take] != b_buf[..take] { return false; }
            remaining -= take;
            row += 1;
            col = 0;
        }
        true
    }
    pub(crate) fn transfer_chunks(&self) -> Option<&[Resource<[u8]>]> { self.package_chunks.get().map(|chunks| chunks.as_ref()) }
    pub(crate) fn remap_chunk_ids(&self, mut map: impl FnMut(crate::authored::PortableId) -> crate::authored::PortableId) -> Option<Self> {
        let ids = self.transfer_chunk_ids();
        let next_ids: Vec<_> = ids.iter().map(|&id| map(id)).collect();
        if next_ids == ids { return None; }
        let chunks = self.package_chunks.get().map(|chunks| {
            chunks.iter().zip(&next_ids).map(|(c, &id)| if c.id() == id { c.clone() } else { c.alias(id) }).collect::<Vec<_>>()
        });
        self.with_chunks(next_ids, chunks)
    }
    pub(crate) fn with_chunks(&self, ids: Vec<crate::authored::PortableId>, chunks: Option<Vec<Resource<[u8]>>>) -> Option<Self> {
        if ids.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != ids.len() { return None; }
        let value = Self {
            package_chunks: Arc::default(),
            package_chunk_ids: Arc::new(OnceLock::from(Arc::from(ids))),
            package_validated: Arc::default(),
            ..self.clone()
        };
        if let Some(chunks) = chunks {
            let _ = value.package_chunks.set(chunks.into());
            let _ = value.package_validated.set(());
        }
        Some(value)
    }
    pub(crate) fn transfer_chunk_ids_if_ready(&self) -> Option<&[crate::authored::PortableId]> {
        (self.package_chunk_ids.get().is_some() || self.package_chunks.get().is_some()).then(|| self.transfer_chunk_ids())
    }
    pub(crate) fn transfer_chunk_ids(&self) -> &[crate::authored::PortableId] {
        self.package_chunk_ids.get_or_init(|| {
            if let Some(chunks) = self.package_chunks.get() { return chunks.iter().map(Resource::id).collect::<Vec<_>>().into(); }
            (0..PackageWindow::new(self.extent, self.bounds, self.byte_coverage).chunks()).map(|_| crate::authored::PortableId::random()).collect::<Vec<_>>().into()
        })
    }
    pub(crate) fn from_verified_words(
        extent: [u32; 2], bounds: [u32; 4], byte_coverage: bool, words: Arc<[u32]>,
        ids: Vec<crate::authored::PortableId>, chunks: Option<Vec<Resource<[u8]>>>,
    ) -> Result<Self, String> {
        let count = u64::from(extent[0].div_ceil(if byte_coverage { 4 } else { 8 })) * u64::from(extent[1]);
        let [x0, y0, x1, y1] = bounds;
        if extent.contains(&0) || extent.iter().any(|v| *v > crate::MAX_EXTENT)
            || x0 > x1 || y0 > y1 || x1 > extent[0] || y1 > extent[1] || count != words.len() as u64
            || PackageWindow::new(extent, bounds, byte_coverage).chunks() != ids.len()
            || ids.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
            || chunks.as_ref().is_some_and(|chunks| chunks.len() != ids.len() || chunks.iter().zip(&ids).any(|(chunk, id)| chunk.id() != *id)) {
            return Err("Invalid verified selection descriptor".into());
        }
        let value = Self { extent, bounds, storage: CoverageStorage::Flat { words: words.into(), exact_bounds: Arc::default(), page_bounds: Arc::default() }, byte_coverage, package_chunks: Arc::default(), package_chunk_ids: Arc::new(OnceLock::from(Arc::<[crate::authored::PortableId]>::from(ids))), words_validated: Arc::new(OnceLock::from(())), package_validated: Arc::default() };
        if let Some(chunks) = chunks {
            value.package_chunks.set(chunks.into()).map_err(|_| "Selection chunk cache already initialized")?;
            value.package_validated.get_or_init(|| ());
        }
        Ok(value)
    }
    pub fn pixels_per_word(&self) -> u32 {
        if self.byte_coverage { 4 } else { 8 }
    }
    pub fn coverage_format(&self) -> u32 {
        if self.byte_coverage { 2 } else { 1 }
    }
    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    pub fn bounds(&self) -> [u32; 4] {
        self.bounds
    }
    pub fn words(&self) -> &[u32] {
        self.words_resource()
    }
    /// Exact `[x0, y0, x1, y1]` bounds of the nonzero coverage, scanned
    /// within the stored bounds, which may be conservative. Empty when none.
    pub fn coverage_bounds(&self) -> [u32; 4] {
        match &self.storage {
            CoverageStorage::Paged { base, pages, .. } => paged_bounds(self.extent, base, pages),
            CoverageStorage::Flat { exact_bounds, .. } => {
                *exact_bounds.get_or_init(|| self.coverage_bounds_in(self.bounds))
            }
        }
    }
    pub fn coverage_bounds_in(&self, bounds:[u32;4]) -> [u32;4] {
        let count = self.pixels_per_word();
        let bits = 32 / count;
        let [x0,y0]=std::array::from_fn(|axis|bounds[axis].max(self.bounds[axis]));
        let [x1,y1]=std::array::from_fn(|axis|bounds[axis+2].min(self.bounds[axis+2]));
        if x0>=x1 || y0>=y1 {return [0;4];}
        let mut result = [u32::MAX, u32::MAX, 0, 0];
        let col_start = (x0 / count) as usize;
        let col_end = x1.div_ceil(count) as usize;
        match &self.storage {
            CoverageStorage::Flat { words, .. } => {
                let stride = self.stride();
                for y in y0..y1 {
                    let row = &words[y as usize * stride..(y as usize + 1) * stride];
                    for (index, &word) in row.iter().enumerate().take(col_end).skip(col_start) {
                        let x=index as u32*count;
                        let start=x0.max(x)-x;let end=x1.min(x+count)-x;
                        let word=word&(u32::MAX<<(start*bits))&(u32::MAX>>((count-end)*bits));
                        if word == 0 { continue; }
                        result[0] = result[0].min(x + word.trailing_zeros() / bits);
                        result[2] = result[2].max(x + count - word.leading_zeros() / bits);
                        result[1] = result[1].min(y);
                        result[3] = y + 1;
                    }
                }
            }
            CoverageStorage::Paged { base, pages, .. } => {
                let pw = self.extent[0].div_ceil(SELECTION_PAGE_SIZE);
                let px0 = x0 / SELECTION_PAGE_SIZE;
                let px1 = x1.div_ceil(SELECTION_PAGE_SIZE);
                let py0 = y0 / SELECTION_PAGE_SIZE;
                let py1 = y1.div_ceil(SELECTION_PAGE_SIZE);
                for py in py0..py1 {
                    let wy0 = y0.max(py * SELECTION_PAGE_SIZE);
                    let wy1 = y1.min((py + 1) * SELECTION_PAGE_SIZE);
                    for px in px0..px1 {
                        let wx0 = x0.max(px * SELECTION_PAGE_SIZE);
                        let wx1 = x1.min((px + 1) * SELECTION_PAGE_SIZE);
                        if let Some((page, pb)) = pages.get(&[px, py]) {
                            if pb[0] >= pb[2] || pb[1] >= pb[3] { continue; }
                            let sx0 = wx0.max(pb[0]);
                            let sx1 = wx1.min(pb[2]);
                            let sy0 = wy0.max(pb[1]);
                            let sy1 = wy1.min(pb[3]);
                            if sx0 >= sx1 || sy0 >= sy1 { continue; }
                            let c0 = ((sx0 - px * SELECTION_PAGE_SIZE) / 4) as usize;
                            let c1 = (sx1 - px * SELECTION_PAGE_SIZE).div_ceil(4) as usize;
                            for y in sy0..sy1 {
                                let row = (y - py * SELECTION_PAGE_SIZE) as usize * 64;
                                for c in c0..c1 {
                                    let x = px * SELECTION_PAGE_SIZE + c as u32 * 4;
                                    let start = sx0.max(x) - x;
                                    let end = sx1.min(x + 4) - x;
                                    let word = page[row + c] & (u32::MAX << (start * 8)) & (u32::MAX >> ((4 - end) * 8));
                                    if word == 0 { continue; }
                                    result[0] = result[0].min(x + word.trailing_zeros() / 8);
                                    result[2] = result[2].max(x + 4 - word.leading_zeros() / 8);
                                    result[1] = result[1].min(y);
                                    result[3] = result[3].max(y + 1);
                                }
                            }
                        } else {
                            match base {
                                SelectionPageBase::Uniform(0) => {}
                                SelectionPageBase::Uniform(_) => {
                                    result[0] = result[0].min(wx0);
                                    result[1] = result[1].min(wy0);
                                    result[2] = result[2].max(wx1);
                                    result[3] = result[3].max(wy1);
                                }
                                SelectionPageBase::Flat(base_flat) => {
                                    let pb = base_flat.flat_page_bounds()[(py * pw + px) as usize];
                                    if pb[0] >= pb[2] || pb[1] >= pb[3] { continue; }
                                    let sub = base_flat.coverage_bounds_in([wx0.max(pb[0]), wy0.max(pb[1]), wx1.min(pb[2]), wy1.min(pb[3])]);
                                    if sub[0] < sub[2] && sub[1] < sub[3] {
                                        result[0] = result[0].min(sub[0]);
                                        result[1] = result[1].min(sub[1]);
                                        result[2] = result[2].max(sub[2]);
                                        result[3] = result[3].max(sub[3]);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if result[0] == u32::MAX { [0; 4] } else { result }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SelectionShape {
    /// Even/odd interiors support holes and disjoint islands.
    Contours(Resource<[Arc<[Point]>]>),
    Repeated(Resource<[Arc<[Point]>]>, Arc<crate::Symmetry>),
    Pixels(Arc<SelectionPixels>),
}

/// Geometry or immutable GPU-produced coverage. Affine placement and inversion are
/// metadata, so layer-local stroke snapshots never duplicate a selection image.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub shape: SelectionShape,
    pub affine: crate::Affine,
    pub inverted: bool,
}
impl Selection {
    pub fn shape_version(&self) -> crate::raster::ContentVersion {
        let name = match &self.shape {
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _) => paths.content_name(),
            SelectionShape::Pixels(pixels) => match &pixels.storage {
                CoverageStorage::Flat { words, .. } => words.content_name(),
                CoverageStorage::Paged { id, .. } => *id,
            },
        };
        let guide = self.repeats().into_iter().flat_map(|s| {
            [s.center.x.to_bits(), s.center.y.to_bits(), s.axis.x.to_bits(), s.axis.y.to_bits(), s.mode as u32, u32::from(s.sections)]
        });
        guide.fold(name.into(), |version, parameter| crate::raster::ContentVersion::derive(u128::from(parameter), &[version]))
    }
    pub fn content_version(&self) -> crate::raster::ContentVersion {
        self.affine.0.into_iter().map(f32::to_bits).chain([u32::from(self.inverted)])
            .fold(self.shape_version(), |version, parameter| crate::raster::ContentVersion::derive(u128::from(parameter), &[version]))
    }

    pub fn coverage_at(&self, point: Point) -> f32 {
        let Some(inverse)=self.affine.inverse() else{return 0.;};
        let p=inverse.map(point);
        if !p.x.is_finite() || !p.y.is_finite() {return 0.;}
        let coverage=match &self.shape {
            SelectionShape::Pixels(pixels)=> {
                let [x0,y0,x1,y1]=pixels.bounds();
                if p.x<x0 as f32 || p.y<y0 as f32 || p.x>=x1 as f32 || p.y>=y1 as f32 {0.}else {
                    let count=pixels.pixels_per_word();let bits=32/count;
                    let word=pixels.word_at(p.y as u32, p.x as usize/count as usize);
                    ((word>>((p.x as u32%count)*bits))&((1<<bits)-1)) as f32/if bits==8 {255.}else{4.}
                }
            }
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _)=> {
                f32::from(self.copies().any(|copy| {
                    let p=copy.point(p);
                    let mut inside=false;let mut boundary=false;
                    for path in paths.iter() {for (a,b) in path.iter().zip(path.iter().cycle().skip(1)).take(path.len()) {
                        let cross=(b.x-a.x)*(p.y-a.y)-(b.y-a.y)*(p.x-a.x);
                        boundary|=cross==0. && p.x>=a.x.min(b.x) && p.x<=a.x.max(b.x) && p.y>=a.y.min(b.y) && p.y<=a.y.max(b.y);
                        if (a.y>p.y)!=(b.y>p.y) && a.x+(p.y-a.y)*(b.x-a.x)/(b.y-a.y)>p.x {inside = !inside;}
                    }}
                    inside || boundary
                }))
            }
        };
        if self.inverted {1.-coverage}else{coverage}
    }
    pub fn empty() -> Self {
        Self {
            shape: SelectionShape::Contours(Vec::new().into()),
            affine: Affine::IDENTITY,
            inverted: false,
        }
    }
    pub fn full() -> Self {
        Self {
            inverted: true,
            ..Self::empty()
        }
    }

    /// Shape validation without reading back or resampling coverage. Pixel bounds
    /// are additionally checked against their contents at the project boundary.
    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.affine.inverse().is_none() {
            return Err(DocumentError::InvalidLayerOperation(
                "Invalid selection transform",
            ));
        }
        match &self.shape {
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _) => {
                if paths
                    .iter()
                    .any(|p| p.len() < 3 || p.iter().any(|v| !v.x.is_finite() || !v.y.is_finite()))
                {
                    return Err(DocumentError::InvalidLayerOperation(
                        "Invalid selection contour",
                    ));
                }
            }
            SelectionShape::Pixels(pixels) => pixels.validate()?,
        }
        Ok(())
    }

    pub fn polygon(points: Vec<Point>) -> Result<Self, DocumentError> {
        if points.len() < 3 || points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return Err(DocumentError::InvalidLayerOperation(
                "A selection needs a closed area",
            ));
        }
        Ok(Self {
            shape: SelectionShape::Contours(vec![points.into()].into()),
            affine: crate::Affine::IDENTITY,
            inverted: false,
        })
    }
    pub fn pixels(pixels: Arc<SelectionPixels>) -> Self {
        Self {
            shape: SelectionShape::Pixels(pixels),
            affine: crate::Affine::IDENTITY,
            inverted: false,
        }
    }
    pub fn contours(&self) -> &[Arc<[Point]>] {
        match &self.shape {
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _) => paths,
            SelectionShape::Pixels(_) => &[],
        }
    }
    pub fn repeated(self, symmetry: crate::Symmetry) -> Self {
        match self.shape {
            SelectionShape::Contours(paths) => Self { shape: SelectionShape::Repeated(paths, Arc::new(symmetry)), ..self },
            _ => self,
        }
    }
    fn repeats(&self) -> Option<crate::Symmetry> {
        match &self.shape { SelectionShape::Repeated(_, symmetry) => Some(**symmetry), _ => None }
    }
    pub fn copies(&self) -> impl Iterator<Item = crate::SymmetryCopy> + Clone {
        crate::SymmetryCopy::all(self.repeats())
    }
    /// Conservative local bounds, including one pixel for boundary sampling.
    pub fn bounds(&self) -> Rect {
        let mut bounds = Rect::EMPTY;
        match &self.shape {
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _) => {
                for copy in self.copies() {
                    for p in paths.iter().flat_map(|c| c.iter()) { bounds.include_circle(copy.point(*p), 1.); }
                }
            }
            SelectionShape::Pixels(pixels) => {
                let [x0, y0, x1, y1] = pixels.bounds;
                if x0 != x1 && y0 != y1 {
                    bounds.include_circle(
                        Point {
                            x: x0 as f32,
                            y: y0 as f32,
                        },
                        1.,
                    );
                    bounds.include_circle(
                        Point {
                            x: x1 as f32,
                            y: y1 as f32,
                        },
                        1.,
                    );
                }
            }
        }
        self.affine.bounds(bounds)
    }
    /// Document bounds of the nonzero coverage, ignoring `inverted` and
    /// without the sampling margin `bounds` adds.
    pub fn coverage_bounds(&self) -> Rect {
        let local = match &self.shape {
            SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _) => {
                Rect::around(self.copies().flat_map(|copy| paths.iter().flat_map(|c| c.iter()).map(move |p| copy.point(*p))))
            }
            SelectionShape::Pixels(pixels) => match pixels.coverage_bounds() {
                [x0, y0, x1, y1] if x0 < x1 && y0 < y1 => Rect {
                    min: Point { x: x0 as f32, y: y0 as f32 },
                    max: Point { x: x1 as f32, y: y1 as f32 },
                },
                _ => Rect::EMPTY,
            },
        };
        self.affine.bounds(local)
    }
    pub fn translated(&self, delta: Point) -> Self {
        Self {
            shape: self.shape.clone(),
            affine: self.affine.then(crate::Affine::translation(delta)),
            inverted: self.inverted,
        }
    }
    /// Compose placement without modifying geometry or resampling coverage.
    /// GPU consumers sample the immutable source only when they need pixels.
    pub fn transformed(&self, affine: crate::Affine) -> Result<Self, DocumentError> {
        let affine = self.affine.then(affine);
        if affine.inverse().is_none() {
            return Err(DocumentError::InvalidLayerOperation(
                "Invalid selection transform",
            ));
        }
        Ok(Self {
            shape: self.shape.clone(),
            affine,
            inverted: self.inverted,
        })
    }
    /// The selection carried by a pixel transform's geometry. Contours map
    /// exactly under perspective, and within a pixel under a mesh, after
    /// clipping away any part with no image; pixel coverage must be resampled
    /// by the renderer instead.
    pub fn mapped(&self, map: &crate::LayerPlacement) -> Result<Self, DocumentError> {
        if let Some(affine)=map.as_affine(){return self.transformed(affine);}
        let invalid=DocumentError::InvalidLayerOperation("Invalid selection transform");
        let SelectionShape::Contours(paths)=&self.shape else{return Err(DocumentError::InvalidLayerOperation(Self::RESAMPLE_PIXELS));};
        let paths=if let Some(mesh)=&map.mesh {map.outer.map_polygons(&mesh.map_polygons(paths,self.affine).ok_or(invalid)?)}
            else {crate::Projective::from_affine(self.affine).then(map.outer).ok_or(invalid)?.map_polygons(paths)};
        Ok(Self{shape:SelectionShape::Contours(paths.into()),affine:crate::Affine::IDENTITY,inverted:self.inverted})
    }
    pub fn needs_resample(&self,map:&crate::LayerPlacement)->bool {matches!(self.shape,SelectionShape::Pixels(_))&&map.as_affine().is_none()}
    /// The error when pixel coverage cannot follow a map without the renderer.
    pub const RESAMPLE_PIXELS: &'static str = "Pixel selections are resampled by the renderer";
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn selection_input_names_share_immutable_coverage_and_include_placement() {
        let polygon=Selection::polygon(vec![Point{x:0.,y:0.},Point{x:8.,y:0.},Point{x:0.,y:8.}]).unwrap();
        for selection in [polygon,Selection::pixels(Arc::new(SelectionPixels::bytes([4,1],[0,0,4,1],vec![0xff804000]).unwrap()))] {
            let name=selection.content_version();
            assert_eq!(selection.clone().content_version().matches(&name),Some(true));
            let mut moved=selection.clone();moved.affine.0[4]+=1.;
            assert_eq!(moved.content_version().matches(&name),Some(false));
            moved.affine=selection.affine;assert_eq!(moved.content_version().matches(&name),Some(true));
            moved.inverted = !selection.inverted;assert_eq!(moved.content_version().matches(&name),Some(false));
            let bytes=serde_json::to_vec(&selection).unwrap();
            let restored:Selection=serde_json::from_slice(&bytes).unwrap();
            assert_eq!(restored,selection);
            assert_eq!(serde_json::to_vec(&restored).unwrap(),bytes);
            assert_eq!(restored.content_version().matches(&name),Some(false));
        }
    }

    #[test]
    fn selection_coverage_samples_packed_values_and_transformed_contours() {
        let bytes=soft_mask();
        assert_eq!(bytes.coverage_at(Point{x:1.5,y:0.5}),64./255.);
        assert_eq!(bytes.coverage_at(Point{x:2.5,y:0.5}),128./255.);
        assert_eq!(bytes.coverage_at(Point{x:-0.5,y:0.5}),0.);
        let bounded=Selection::pixels(Arc::new(SelectionPixels::bytes([4,1],[1,0,3,1],vec![u32::MAX]).unwrap()));
        assert_eq!(bounded.coverage_at(Point{x:0.5,y:0.5}),0.);
        assert_eq!(bounded.coverage_at(Point{x:1.5,y:0.5}),1.);
        let nibble=Selection::pixels(Arc::new(SelectionPixels::new([4,1],[0,0,4,1],vec![0x4320]).unwrap()));
        assert_eq!(nibble.coverage_at(Point{x:1.5,y:0.5}),0.5);
        let mut contour=Selection::polygon(vec![Point{x:0.,y:0.},Point{x:10.,y:0.},Point{x:10.,y:10.},Point{x:0.,y:10.}]).unwrap().translated(Point{x:20.,y:30.});
        assert_eq!(contour.coverage_at(Point{x:25.,y:35.}),1.);
        assert_eq!(contour.coverage_at(Point{x:20.,y:35.}),1.);
        assert_eq!(contour.coverage_at(Point{x:5.,y:5.}),0.);
        contour.inverted=true;
        assert_eq!(contour.coverage_at(Point{x:25.,y:35.}),0.);
        assert_eq!(contour.coverage_at(Point{x:5.,y:5.}),1.);
    }

    fn soft_mask() -> Selection {
        Selection::pixels(Arc::new(
            SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff804020]).unwrap(),
        ))
    }

    use crate::operation_test_support as fixture;
    use fixture::*;
    #[test]
    fn saved_selection_roundtrip_and_working_copy_are_independent() {
        let mut doc=fixture::document([64,64],&["Ink","Hair"]);let original=soft_mask();saved(&mut doc,"Hair",original.clone());let id=id(&doc,"Hair");let OccurrenceContent::Selection(handle)=occurrence(&doc,"Hair").content else{panic!("selection")};
        let portable=encoded(&doc);let artwork=doc.artwork.clone();let properties=SelectionMaskProperties {opacity:0.35,..Default::default()};doc.working.selection_overlays.properties.insert(handle,properties.clone());doc.working.selection_overlays.visibility.insert(id,false);assert_eq!(doc.artwork,artwork);assert_eq!(encoded(&doc),portable);assert!(!doc.effective_visibility(id));let mut editor=Editor::new(doc);let saved_checkpoint=editor.checkpoint();let loaded=editor.document().saved_selection(id).unwrap();let (SelectionShape::Pixels(saved),SelectionShape::Pixels(copy))=(&original.shape,&loaded.shape) else{panic!("pixels")};assert!(Arc::ptr_eq(saved,copy));
        editor.perform(editor.document().selection_edit(SelectionTarget::Current,loaded.clone()).unwrap()).unwrap();assert_eq!(editor.checkpoint(),saved_checkpoint);let edit=editor.document().selection_edit(SelectionTarget::Saved(id),Selection::full()).unwrap();assert!(!edit.changes_image(editor.document()));editor.perform(edit).unwrap();assert_ne!(editor.checkpoint(),saved_checkpoint);assert_eq!(editor.document().working.selection,Some(loaded));editor.undo().unwrap();assert_eq!(editor.document().saved_selection(id).unwrap(),original);editor.redo().unwrap();
        let restored=roundtrip(editor.document());let restored_id=fixture::id(&restored,"Hair");let OccurrenceContent::Selection(restored_handle)=occurrence(&restored,"Hair").content else{panic!("selection")};assert_eq!(restored.saved_selection(restored_id).unwrap(),Selection::full());assert_eq!(occurrence(&restored,"Hair").name.as_ref(),"Hair");assert!(restored.artwork.selections.get(restored_handle).is_some());assert!(restored.working.selection_overlays.properties.is_empty());assert!(restored.working.selection_overlays.visibility.is_empty());assert!(restored.effective_visibility(restored_id));assert!(restored.working.selection.is_none());
        editor.perform(editor.document().delete_layers_edit(&[id]).unwrap()).unwrap();assert_eq!(editor.document().working.selection,Some(original));editor.undo().unwrap();assert!(editor.document().scene().occurrence(id).is_some());
    }
    #[test]
    fn saved_selection_resolves_group_placement_and_checks_ancestor_locks() {
        let mut doc=fixture::document([64,64],&["Ink","Character","Hair"]);let group=nest(&mut doc,"Character",&["Hair"]);occurrence_mut(&mut doc,"Character").offset=[12, 8];saved(&mut doc,"Hair",soft_mask());let id=fixture::id(&doc,"Hair");let target=fixture::target(&doc,"Hair");let world=doc.saved_selection(id).unwrap();assert_eq!(world.affine,doc.local_to_document(target));let replacement=world.translated(Point{x:2.,y:4.});doc.apply(doc.selection_edit(SelectionTarget::Saved(id),replacement.clone()).unwrap()).unwrap();assert_eq!(doc.saved_selection(id).unwrap(),replacement);
        let mut locked=doc.scene().occurrence(group).unwrap().clone();locked.locked=true;doc.apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,group,Some(locked)).unwrap())).unwrap();assert!(doc.selection_edit(SelectionTarget::Saved(id),Selection::empty()).is_err());assert!(doc.selection_edit(SelectionTarget::Current,Selection::empty()).is_ok());assert!(doc.saved_selection(id).is_ok());assert!(doc.saved_selection(fixture::id(&doc,"Ink")).is_err());
    }
    #[test]
    fn selection_nodes_reject_artwork_and_project_limits_include_saved_coverage() {
        let mut doc=fixture::document([64,64],&["Ink","Region"]);saved(&mut doc,"Region",soft_mask());let id=fixture::id(&doc,"Region");let region=occurrence(&doc,"Region").clone();let mask=doc.artwork.coverage.next_handle();let coverage=CoverageSnapshot::reveal_all(mask,[64;2],[0;2]);doc.artwork.coverage.insert(PortableId::random(),coverage.source).unwrap();
        for mutate in [|o:&mut Occurrence|o.opacity=0.5,|o:&mut Occurrence|o.attachment = crate::Attachment::Clip,|o:&mut Occurrence|o.alpha_locked=true,
            |o:&mut Occurrence|o.visible=false,|o:&mut Occurrence|o.reference=true,|o:&mut Occurrence|o.offset=[1,0]] {let mut invalid=region.clone();mutate(&mut invalid);assert!(doc.clone().apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,id,Some(invalid)).unwrap())).is_err());}
        let mut invalid=region.clone();invalid.mask=Some(coverage.use_);assert!(doc.clone().apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,id,Some(invalid)).unwrap())).is_err());let mut missing=doc.artwork.clone();let OccurrenceContent::Selection(handle)=region.content else{panic!("selection")};missing.selections.remove(handle);assert!(Document::from_artwork(missing).is_err());
        let bytes=encoded(&doc);let source=crate::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();let outcome=crate::package::codec::open(source,ProjectLimits {raster_bytes:3,..Default::default()},&std::sync::atomic::AtomicBool::new(false)).unwrap();assert!(!matches!(outcome,crate::package::codec::OpenOutcome::Candidate {..}));let restored=roundtrip(&fixture::document([64,64],&["Ink"]));assert!(restored.artwork.selections.is_empty());assert_ne!(Selection::empty(),Selection::full());assert!(Selection::empty().validate().is_ok());
    }
    #[test]
    fn saved_rows_do_not_interrupt_artwork_clipping_or_accept_raster_edits() {
        let mut doc=fixture::document([64,64],&["Highlights","Region","Ink"]);saved(&mut doc,"Region",Selection::empty());occurrence_mut(&mut doc,"Highlights").attachment = crate::Attachment::Clip;let saved_id=fixture::id(&doc,"Region");let clip=fixture::id(&doc,"Highlights");let base=fixture::id(&doc,"Ink");let target=fixture::target(&doc,"Region");assert_eq!(doc.clipping_base(clip),Some(base));assert_eq!(doc.clipping_stack_top(base),Some(clip));assert!(doc.target_raster(target).is_none());assert!(doc.apply(Edit::SetRaster {target,revision:Default::default()}).is_err());let mut invalid=doc.scene().occurrence(saved_id).unwrap().clone();invalid.opacity=0.5;assert!(doc.apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,saved_id,Some(invalid)).unwrap())).is_err());
    }
    #[test]
    fn affine_placement_keeps_source_and_composes_with_local_offsets() {
        let pixels = Arc::new(SelectionPixels::new([8, 1], [2, 0, 4, 1], vec![0x4400]).unwrap());
        let original = Selection::pixels(pixels.clone());
        let transform = crate::Affine::around(
            Point { x: 2., y: 3. },
            [2., -3.],
            0.4,
            Point { x: 5., y: 7. },
        );
        let placed = original
            .transformed(transform)
            .unwrap()
            .translated(Point { x: -12., y: 21. });
        let SelectionShape::Pixels(shared) = &placed.shape else {
            panic!("pixels")
        };
        assert!(Arc::ptr_eq(shared, &pixels));
        assert_eq!(
            placed.bounds(),
            transform
                .then(crate::Affine::translation(Point { x: -12., y: 21. }))
                .bounds(original.bounds())
        );
        let restored = placed
            .transformed(placed.affine.inverse().unwrap())
            .unwrap();
        for (a, b) in restored.affine.0.into_iter().zip(crate::Affine::IDENTITY.0) {
            assert!((a - b).abs() < 0.0001);
        }
        assert!(original.transformed(crate::Affine([0.; 6])).is_err());
        assert_eq!(original.affine, crate::Affine::IDENTITY);
    }
    #[test]
    fn perspective_clips_contours_beyond_the_horizon() {
        use crate::{Projective, LayerPlacement};
        let source = Rect { min: Point::default(), max: Point { x: 100., y: 100. } };
        let quad = [Point { x: 40., y: 0. }, Point { x: 60., y: 0. }, Point { x: 100., y: 100. }, Point { x: 0., y: 100. }];
        let map = LayerPlacement::from_projective(Projective::rect_to_quad(source, quad).unwrap());
        let tall = Selection::polygon(vec![
            Point { x: 0., y: 0. },
            Point { x: 100., y: 0. },
            Point { x: 100., y: 1000. },
            Point { x: 0., y: 1000. },
        ])
        .unwrap();
        let tall = tall.mapped(&map).unwrap();
        let [clipped] = tall.contours() else { panic!("one ring") };
        assert!(clipped.len() == 4 && clipped.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        assert!(clipped.iter().all(|p| p.y >= -1.), "the part with no image is clipped away");
        let beyond = Selection::polygon(vec![
            Point { x: 0., y: 200. },
            Point { x: 10., y: 200. },
            Point { x: 5., y: 300. },
        ])
        .unwrap();
        assert!(beyond.mapped(&map).unwrap().contours().is_empty());
        assert!(beyond.mapped(&LayerPlacement::from_projective(Projective([f32::NAN; 9]))).is_err());
        let pixels = Selection::pixels(Arc::new(SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x4444]).unwrap()));
        assert_eq!(
            pixels.mapped(&map),
            Err(DocumentError::InvalidLayerOperation(Selection::RESAMPLE_PIXELS))
        );
    }
    #[test]
    fn packed_coverage_bounds_clip_partial_words_and_empty_windows() {
        for byte_coverage in [false,true] {
            let count=if byte_coverage {4}else{8};let bits=32/count;let extent=[count*3,4];
            let mut words=vec![0;12];
            for (x,y,value) in [(0,0,1),(0,1,2),(2,1,3),(count+1,2,1),(2*count-1,2,2),(3*count-1,3,4)] {
                words[(y*3+x/count) as usize]|=value<<((x%count)*bits);
            }
            let pixels=if byte_coverage {SelectionPixels::bytes(extent,[0,0,extent[0],4],words)}
                else {SelectionPixels::new(extent,[0,0,extent[0],4],words)}.unwrap();
            assert_eq!(pixels.coverage_bounds(),[0,0,extent[0],4]);
            for (window,expected) in [
                ([1,1,2*count-1,3],[2,1,count+2,3]),
                ([1,1,count,2],[2,1,3,2]),
                ([count,2,2*count-1,3],[count+1,2,count+2,3]),
                ([count,1,2*count,3],[count+1,2,2*count,3]),
                ([count,1,count+1,3],[0;4]),
                ([2,1,2,3],[0;4]),
                ([0,2,extent[0],2],[0;4]),
                ([extent[0]+1,0,extent[0]+2,4],[0;4]),
                ([extent[0],3,0,1],[0;4]),
            ] {assert_eq!(pixels.coverage_bounds_in(window),expected,"byte coverage {byte_coverage}, window {window:?}");}
            let empty=if byte_coverage {SelectionPixels::bytes(extent,[0,0,extent[0],4],vec![0;12])}
                else {SelectionPixels::new(extent,[0,0,extent[0],4],vec![0;12])}.unwrap();
            assert_eq!(empty.coverage_bounds_in([1,1,2*count-1,3]),[0;4]);
            assert_eq!(empty.coverage_bounds(),[0;4]);
        }
    }

    #[test]
    fn packed_coverage_validation_checks_all_nibbles_and_dimensions() {
        for value in 0..16 {
            for shift in (0..32).step_by(4) {
                assert_eq!(
                    SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![value << shift]).is_ok(),
                    value <= 4
                );
            }
        }
        for (extent, bounds, words) in [
            ([0, 1], [0, 0, 0, 1], vec![]),
            ([9, 1], [0, 0, 9, 1], vec![0]),
            ([1, 1], [0, 0, 2, 1], vec![0]),
            ([1, 1], [1, 0, 0, 1], vec![0]),
            ([u32::MAX, u32::MAX], [0, 0, 1, 1], vec![0]),
        ] {
            assert!(SelectionPixels::new(extent, bounds, words).is_err());
        }
    }
    #[test]
    fn translating_and_inverting_share_immutable_selection_storage() {
        let pixels = Arc::new(SelectionPixels::new([8, 1], [2, 0, 4, 1], vec![0x4400]).unwrap());
        let original = Selection::pixels(pixels.clone());
        let mut moved = original.translated(Point { x: -2., y: 7.5 });
        moved.inverted = true;
        let SelectionShape::Pixels(shared) = &moved.shape else {
            panic!("pixels")
        };
        assert!(Arc::ptr_eq(shared, &pixels));
        assert!(!original.inverted);
        assert_eq!(original.affine, crate::Affine::IDENTITY);
        assert_eq!(
            moved.bounds(),
            Rect {
                min: Point { x: -1., y: 6.5 },
                max: Point { x: 3., y: 9.5 }
            }
        );

        let polygon = Selection::polygon(vec![
            Point { x: 1., y: 1. },
            Point { x: 5., y: 1. },
            Point { x: 5., y: 5. },
        ])
        .unwrap();
        let moved = polygon.translated(Point { x: 10., y: -4. });
        assert!(Arc::ptr_eq(&polygon.contours()[0], &moved.contours()[0]));
        assert_eq!(
            moved.bounds(),
            Rect {
                min: Point { x: 10., y: -4. },
                max: Point { x: 16., y: 2. }
            }
        );
    }
}

#[cfg(test)]
mod refinement_tests {
    use super::*;
    use crate::operation_test_support as fixture;
    use fixture::*;
    fn mask(word:u32)->Selection {Selection::pixels(Arc::new(SelectionPixels::bytes([4,1],[0,0,4,1],vec![word]).unwrap()))}
    fn document()->Document {let mut doc=fixture::document([4,1],&["Ink","Mask"]);saved(&mut doc,"Mask",Selection::empty());doc}
    #[test]
    fn refined_selections_keep_original_undo_and_final_redo() {
        for current in [false,true] {let doc=document();let saved=id(&doc,"Mask");let target=if current{SelectionTarget::Current}else{SelectionTarget::Saved(saved)};let original=doc.clone();let mut editor=Editor::new(doc);editor.perform(editor.document().selection_edit(target,mask(0xff000000)).unwrap()).unwrap();let checkpoint=editor.checkpoint();for word in [0xff800000,0xff808000]{editor.refine_selection(target,mask(word),editor.document().revision).unwrap();}assert_eq!(editor.checkpoint()==checkpoint,current);editor.undo().unwrap();assert_eq!(editor.document().working.selection,original.working.selection);assert_eq!(editor.document().saved_selection(saved).unwrap(),Selection::empty());assert!(!editor.can_undo());editor.redo().unwrap();let coverage=match target{SelectionTarget::Current=>editor.document().working.selection.clone().unwrap(),SelectionTarget::Saved(id)=>editor.document().saved_selection(id).unwrap()};assert_eq!(coverage,mask(0xff808000));}
    }
    #[test]
    fn refinement_rejects_stale_revision_and_undo_branches() {
        let mut editor=Editor::new(document());editor.perform(editor.document().selection_edit(SelectionTarget::Current,mask(0xff)).unwrap()).unwrap();let revision=editor.document().revision;let mut working=editor.document().working.clone();working.selection=None;editor.perform(Edit::Working(working)).unwrap();assert!(editor.refine_selection(SelectionTarget::Current,mask(0xff00),revision).is_err());assert!(editor.document().working.selection.is_none());editor.undo().unwrap();assert!(editor.refine_selection(SelectionTarget::Current,mask(0xff00),editor.document().revision).is_err());assert!(editor.can_redo());
    }
    #[test]
    fn withdrawn_refinements_leave_no_history() {
        for current in [false,true] {let mut doc=document();let saved_id=id(&doc,"Mask");let OccurrenceContent::Selection(h)=occurrence(&doc,"Mask").content else{panic!("selection")};doc.artwork.selections.get_mut(h).unwrap().selection=mask(0xff);doc.working.selection=Some(mask(0xff00));let target=if current{SelectionTarget::Current}else{SelectionTarget::Saved(saved_id)};let mut editor=Editor::new(doc);editor.perform(editor.document().ruler_edit(Vec::new()).unwrap()).unwrap();let (original,checkpoint)=(editor.document().clone(),editor.checkpoint());editor.perform(editor.document().selection_edit(target,mask(0xff000000)).unwrap()).unwrap();editor.refine_selection(target,mask(0xff800000),editor.document().revision).unwrap();assert!(editor.withdraw_selection(target,editor.document().revision-1).is_err());editor.withdraw_selection(target,editor.document().revision).unwrap();assert_eq!(editor.document().working.selection,original.working.selection);assert_eq!(editor.document().saved_selection(saved_id),original.saved_selection(saved_id));assert_eq!(editor.checkpoint(),checkpoint);assert!(!editor.can_redo());editor.undo().unwrap();assert!(!editor.can_undo());assert!(editor.withdraw_selection(target,editor.document().revision).is_err());}
    }

    #[test]
    fn paged_equality_handles_distinct_ids_and_skips_unchanged_pages() {
        let extent = [4000u32, 4000];
        let mut dab_a = vec![u32::MAX; SELECTION_PAGE_WORDS];
        dab_a[0] = 0;
        let dab_a: Arc<[u32]> = dab_a.into();
        let mut dab_b = vec![u32::MAX; SELECTION_PAGE_WORDS];
        dab_b[64 * 100 + 10] = 0;
        let dab_b: Arc<[u32]> = dab_b.into();

        let sel_a = SelectionPixels::from_pages(
            extent,
            SelectionPageBase::Uniform(255),
            SelectionPages::from([([4, 4], (dab_a.clone(), [1024, 1024, 1280, 1280]))]),
        )
        .unwrap();
        let sel_a_distinct_id = SelectionPixels::from_pages(
            extent,
            SelectionPageBase::Uniform(255),
            SelectionPages::from([
                ([4, 4], (Arc::from(dab_a.as_ref()), [1024, 1024, 1280, 1280])),
                ([1, 1], (Arc::from(vec![u32::MAX; SELECTION_PAGE_WORDS]), [256, 256, 512, 512])),
            ]),
        )
        .unwrap();
        let sel_b = SelectionPixels::from_pages(
            extent,
            SelectionPageBase::Uniform(255),
            SelectionPages::from([
                ([4, 4], (dab_a, [1024, 1024, 1280, 1280])),
                ([4, 15], (dab_b, [1024, 3840, 1280, 4000])),
            ]),
        )
        .unwrap();
        assert_eq!(sel_a.bounds(), [0, 0, 4000, 4000]);
        assert_eq!(sel_b.bounds(), [0, 0, 4000, 4000]);
        assert_eq!(sel_a, sel_a_distinct_id, "distinct IDs with equal coverage must compare equal");
        let start = std::time::Instant::now();
        for _ in 0..8 {
            assert_ne!(sel_a, sel_b);
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(50),
            "8 comparisons of 4000x4000 paged selections sharing base and unchanged page took {elapsed:?}"
        );
    }

    #[test]
    fn paged_flat_base_rejects_nesting_and_keeps_exact_cached_bounds() {
        let extent = [512u32, 512];
        let stride = (extent[0] / 4) as usize;
        let mut flat_words = vec![0u32; stride * extent[1] as usize];
        for y in 40..320u32 {
            for x in 30..400u32 {
                flat_words[y as usize * stride + (x / 4) as usize] |= 0xffu32 << ((x % 4) * 8);
            }
        }
        let flat = Arc::new(SelectionPixels::bytes_from_words(extent, flat_words).unwrap());
        assert_eq!(flat.coverage_bounds(), [30, 40, 400, 320]);

        let zero_page: Arc<[u32]> = vec![0u32; SELECTION_PAGE_WORDS].into();
        let paged = Arc::new(
            SelectionPixels::from_pages(
                extent,
                SelectionPageBase::Flat(flat.clone()),
                SelectionPages::from([([0, 0], (zero_page.clone(), [0; 4]))]),
            )
            .unwrap(),
        );
        assert!(
            SelectionPixels::from_pages(extent, SelectionPageBase::Flat(paged.clone()), SelectionPages::new()).is_err(),
            "from_pages must refuse a paged base"
        );
        let u4 = Arc::new(SelectionPixels::new(extent, [0; 4], vec![0u32; (extent[0] / 8 * extent[1]) as usize]).unwrap());
        assert!(
            SelectionPixels::from_pages(extent, SelectionPageBase::Flat(u4), SelectionPages::new()).is_err(),
            "from_pages must refuse a u4 base"
        );
        let wrong_extent = Arc::new(SelectionPixels::bytes([256, 256], [0; 4], vec![0u32; 64 * 256]).unwrap());
        assert!(
            SelectionPixels::from_pages(extent, SelectionPageBase::Flat(wrong_extent), SelectionPages::new()).is_err(),
            "from_pages must refuse a mismatched extent base"
        );

        let before_resident = paged.resident_bytes();
        assert_eq!(paged.coverage_bounds(), [30, 40, 400, 320]);
        assert_eq!(paged.resident_bytes(), before_resident, "coverage_bounds must not materialize flat words");
        assert_eq!(paged.coverage_bounds(), paged.coverage_bounds_in([0, 0, extent[0], extent[1]]));

        let erased_left = SelectionPixels::from_pages(
            extent,
            SelectionPageBase::Flat(flat),
            SelectionPages::from([
                ([0, 0], (zero_page.clone(), [0; 4])),
                ([0, 1], (zero_page, [0; 4])),
            ]),
        )
        .unwrap();
        assert_eq!(erased_left.coverage_bounds(), [256, 40, 400, 320]);
        assert_eq!(erased_left.coverage_bounds(), erased_left.coverage_bounds_in([0, 0, extent[0], extent[1]]));

        let flat_ref = SelectionPixels::bytes(extent, erased_left.bounds(), Arc::<[u32]>::from(erased_left.words().to_vec())).unwrap();
        let mut trace_paged = crate::authored::vector::ContourTrace::new(erased_left.clone());
        let mut trace_flat = crate::authored::vector::ContourTrace::new(flat_ref.clone());
        let contours_paged = loop { if let Some(c) = trace_paged.advance(1_000_000) { break c; } };
        let contours_flat = loop { if let Some(c) = trace_flat.advance(1_000_000) { break c; } };
        assert_eq!(contours_paged, contours_flat);
        assert_eq!(
            erased_left.package_chunks().unwrap().iter().map(|c| c.as_ref()).collect::<Vec<_>>(),
            flat_ref.package_chunks().unwrap().iter().map(|c| c.as_ref()).collect::<Vec<_>>(),
        );
    }
}
