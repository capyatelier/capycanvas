use super::*;
use layer_core::sample_remap::GridMap;

pub(super) trait PhotoSink {
    type Rows;
    type Output;
    fn reduction(&self, _extent: [u32; 2]) -> u32 { 1 }
    fn start(&self, extent: [u32; 2], interpretation: SourceInterpretation, max_bytes: usize) -> Result<Self::Rows, String>;
    fn push(&self, rows: &mut Self::Rows, row: &[u8]) -> Result<(), String>;
    fn finish(&self, rows: Self::Rows, resolution: Option<layer_core::ImageResolution>, orientation: u16, max_bytes: impl FnOnce(usize) -> usize) -> Result<Self::Output, String>;
    fn whole(&self, source: SourceImage, resolution: Option<layer_core::ImageResolution>, orientation: u16, max_bytes: impl FnOnce(usize) -> usize) -> Result<Self::Output, String>;
}

pub(super) struct FullSource;

impl PhotoSink for FullSource {
    type Rows = SourceBuilder;
    type Output = SourceImage;
    fn start(&self, extent: [u32; 2], interpretation: SourceInterpretation, max_bytes: usize) -> Result<SourceBuilder, String> {
        SourceBuilder::new(extent, interpretation, max_bytes)
    }
    fn push(&self, rows: &mut SourceBuilder, row: &[u8]) -> Result<(), String> {
        rows.push_row(row)
    }
    fn finish(&self, rows: SourceBuilder, resolution: Option<layer_core::ImageResolution>, orientation: u16, max_bytes: impl FnOnce(usize) -> usize) -> Result<SourceImage, String> {
        self.whole(rows.finish()?, resolution, orientation, max_bytes)
    }
    fn whole(&self, source: SourceImage, resolution: Option<layer_core::ImageResolution>, orientation: u16, max_bytes: impl FnOnce(usize) -> usize) -> Result<SourceImage, String> {
        let max_bytes = max_bytes(source.resident_bytes());
        super::orientation::normalize(source, resolution, orientation, max_bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhotoPreview {
    pub extent: [u32; 2],
    pub rgba: Vec<u8>,
}

pub(super) struct BoundedPreview<'a> {
    pub bound: u32,
    pub cancelled: &'a std::sync::atomic::AtomicBool,
}

impl PhotoSink for BoundedPreview<'_> {
    type Rows = crate::EncodedPreview;
    type Output = PhotoPreview;
    fn reduction(&self, extent: [u32; 2]) -> u32 {
        let longest = extent[0].max(extent[1]);
        [8, 4, 2].into_iter().find(|factor| longest / factor >= self.bound).unwrap_or(1)
    }
    fn start(&self, extent: [u32; 2], interpretation: SourceInterpretation, _max_bytes: usize) -> Result<crate::EncodedPreview, String> {
        crate::EncodedPreview::new(extent, [self.bound; 2], RgbSpace::Srgb, &interpretation)
    }
    fn push(&self, rows: &mut crate::EncodedPreview, row: &[u8]) -> Result<(), String> {
        check_cancel(self.cancelled)?;
        rows.push(row)
    }
    fn finish(&self, rows: crate::EncodedPreview, _resolution: Option<layer_core::ImageResolution>, orientation: u16, _max_bytes: impl FnOnce(usize) -> usize) -> Result<PhotoPreview, String> {
        let (extent, pixels) = rows.finish()?;
        let (map, extent_out) = GridMap::exif(orientation, extent).ok_or("Invalid source orientation")?;
        let oriented: Vec<[f32; 4]> = (0..extent_out[1] as i64)
            .flat_map(|y| (0..extent_out[0] as i64).map(move |x| [x, y]))
            .map(|p| map.source(p))
            .map(|[x, y]| pixels[y as usize * extent[0] as usize + x as usize])
            .collect();
        let target = SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
        let mut rgba = vec![0; oriented.len() * 4];
        crate::WorkingEncoder::new(RgbSpace::Srgb, &target, Default::default())?.encode_premultiplied(&oriented, &mut rgba, None, [0, 0])?;
        Ok(PhotoPreview { extent: extent_out, rgba })
    }
    fn whole(&self, source: SourceImage, _resolution: Option<layer_core::ImageResolution>, orientation: u16, _max_bytes: impl FnOnce(usize) -> usize) -> Result<PhotoPreview, String> {
        self.source(&source, orientation)
    }
}

impl BoundedPreview<'_> {
    pub(super) fn source(&self, source: &SourceImage, orientation: u16) -> Result<PhotoPreview, String> {
        let mut rows = self.start(source.extent, source.interpretation.clone(), 0)?;
        let mut reader = source.rows();
        let mut row = vec![0; source.extent[0] as usize * source.interpretation.pixel_bytes()];
        for y in 0..source.extent[1] {
            reader.read(y, &mut row)?;
            self.push(&mut rows, &row)?;
        }
        self.finish(rows, None, orientation, |_| 0)
    }
}
