use layer_color::photo::{DeliveryMetadata, ExportMetadata};
use layer_core::authored::{ArtworkCapture, PortableId, Resource, SceneScope};
use layer_core::color::hdr::{LocalToneGuide, SdrRendition};
use layer_core::color::source::{SourceImage, SourceInterpretation};
use layer_core::color::{DocumentColor, PixelDescriptor};
use layer_core::raster::TileBlob;
use layer_core::{ImageResolution, MemoryReservation};
use layer_psd::{BakedLayerPixels, PsdBakeKey, PsdBaker, PsdExportError, analyze_psd_export};
use layer_render_wgpu::snapshot::{Band, CaptureControl, OutputPixels, OutputSource, SnapshotGpu, SnapshotRenderer, scoped_source};
use layer_ui::{ColorFeatureError, ExportFormat, ExportRecipe};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Seek, Write};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(crate) fn prepare_capture_renderer(
    gpu: &SnapshotGpu,
    capture: ArtworkCapture,
    recipe: &ExportRecipe,
    control: CaptureControl,
) -> Result<SnapshotRenderer, ColorFeatureError> {
    let composition = capture.composition();
    recipe.validate_for_composition(composition)?;
    let extent = recipe.output_extent(composition.size)?;
    let metadata = recipe.delivery_metadata_for_artwork(&capture.artwork)?;
    let mut renderer = gpu.capture(capture, control).map_err(|e| e.to_string())?;
    renderer.set_output_extent(extent)?;
    renderer.set_output_metadata(metadata)?;
    Ok(renderer)
}

pub fn write_output(
    source: &mut OutputSource<'_>,
    output: impl Write + Seek,
    recipe: &ExportRecipe,
) -> Result<layer_color::OutputStatistics, ColorFeatureError> {
    let (target, matte, clip) = (recipe.interpretation(), recipe.background.matte(), recipe.format.maps_hdr_range());
    match recipe.format {
        ExportFormat::Exr => source.write_exr(output),
        ExportFormat::Png => source.write_png(output, &target, recipe.encoding, matte),
        ExportFormat::Tiff => source.write_tiff(output, &target, recipe.encoding, matte),
        ExportFormat::Jpeg => source.write_jpeg(
            output,
            &target,
            recipe.encoding,
            matte.ok_or(ColorFeatureError::ExportCombination)?,
            recipe.jpeg_quality,
        ),
        ExportFormat::Webp => source.write_webp(output, &target, recipe.encoding, matte),
        ExportFormat::PngHdr | ExportFormat::PngHdrMapped => source.write_hdr_png(output, clip),
        ExportFormat::JpegHdr | ExportFormat::JpegHdrMapped | ExportFormat::AvifHdr | ExportFormat::AvifHdrMapped => {
            let format = recipe.format.gainmap().ok_or(ColorFeatureError::ExportCombination)?;
            source.write_gainmap(output, format, recipe.jpeg_quality, matte, clip)
        }
        ExportFormat::Psd | ExportFormat::Svg => return Err(ColorFeatureError::ExportCombination),
    }.map_err(ColorFeatureError::from)
}

#[derive(Serialize, Deserialize)]
struct Guide {
    extent: [u32; 2],
    document_extent: [u32; 2],
    peak: f32,
}

#[derive(Serialize, Deserialize)]
struct Identity {
    extent: [u32; 2],
    resolution: Option<ImageResolution>,
    interpretation: SourceInterpretation,
    tiles: Vec<([u32; 2], PortableId, PixelDescriptor)>,
}

#[derive(Serialize, Deserialize)]
struct Raster {
    color: DocumentColor,
    extent: [u32; 2],
    output_extent: [u32; 2],
    resolution: Option<ImageResolution>,
    photo: [Option<Resource<[u8]>>; 3],
    policy: ExportMetadata,
    rendition: Option<SdrRendition>,
    identity: Option<Identity>,
}

#[derive(Serialize, Deserialize)]
enum Header {
    Raster(Box<Raster>),
    Psd,
}

pub struct ExportRequest {
    pub bytes: Vec<u8>,
    pub reservations: Vec<MemoryReservation>,
}

const REQUEST_AND_WORKER_COPY: u64 = 2;

impl ExportRequest {
    fn admit(&mut self, bytes: u64) -> Result<(), ColorFeatureError> {
        let reservation = layer_core::MemoryBudget::process().admit_import(bytes.saturating_mul(REQUEST_AND_WORKER_COPY)).ok_or_else(too_large)?;
        self.reservations.push(reservation);
        Ok(())
    }

    fn reserve_pixels(&mut self, [width, height]: [u32; 2]) -> Result<(), ColorFeatureError> {
        let bytes = (u64::from(width) * 16 + 4) * u64::from(height);
        self.admit(bytes)?;
        self.bytes.try_reserve(usize::try_from(bytes).map_err(|_| too_large())?).map_err(|_| too_large())
    }

    fn sink<'a>(&'a mut self) -> impl FnMut(Band) + 'a {
        move |(count, pixels)| {
            self.bytes.extend(count.to_le_bytes());
            self.bytes.extend(pixels.iter().flat_map(|pixel| pixel.map(f32::to_le_bytes)).flatten());
        }
    }

    fn sized(&mut self, bytes: &[u8]) -> Result<(), ColorFeatureError> {
        self.admit(bytes.len() as u64 + 8)?;
        self.bytes.extend((bytes.len() as u64).to_le_bytes());
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn json(&mut self, value: &impl Serialize) -> Result<(), ColorFeatureError> {
        self.sized(&serde_json::to_vec(value).map_err(|e| e.to_string())?)
    }
}

fn too_large() -> ColorFeatureError {
    layer_ui::DRAWING_MEMORY_EXCEEDED.to_string().into()
}

pub async fn request(gpu: SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, control: CaptureControl,
) -> Result<ExportRequest, ColorFeatureError> {
    recipe.validate()?;
    let mut renderer = prepare_capture_renderer(&gpu, capture.clone(), &recipe, control.clone())?;
    let mut request = ExportRequest { bytes: Vec::new(), reservations: Vec::new() };
    match recipe.format {
        ExportFormat::Psd => psd_request(&renderer, &capture, &recipe, &mut request, &control).await?,
        ExportFormat::Svg => return Err(ColorFeatureError::ExportCombination),
        _ => raster_request(&mut renderer, &recipe, &mut request).await?,
    }
    Ok(request)
}

async fn raster_request(renderer: &mut SnapshotRenderer, recipe: &ExportRecipe, request: &mut ExportRequest) -> Result<(), ColorFeatureError> {
    let mut unread = Bands::default();
    let source = renderer.output_with(&mut unread);
    let exact = matches!(recipe.format, ExportFormat::Png | ExportFormat::Tiff | ExportFormat::Webp)
        && source.exact(&recipe.interpretation(), recipe.encoding, recipe.background.matte()).is_some();
    let OutputSource { color, extent, output_extent, metadata, rendition, identity, .. } = source;
    let identity = identity.filter(|_| exact);
    let header = Raster {
        color,
        extent,
        output_extent,
        resolution: metadata.resolution,
        photo: [metadata.photo.exif, metadata.photo.xmp, metadata.photo.iptc],
        policy: metadata.policy,
        rendition,
        identity: identity.as_ref().map(|image| Identity {
            extent: image.extent,
            resolution: image.resolution,
            interpretation: image.interpretation.clone(),
            tiles: image.tiles.iter().map(|(coordinate, tile)| (*coordinate, tile.resource_id(), tile.descriptor)).collect(),
        }),
    };
    request.json(&(recipe, Header::Raster(Box::new(header))))?;
    let guide = match identity {
        Some(_) => None,
        None => {
            request.reserve_pixels(extent)?;
            renderer.read_back_async(request.sink()).await.map_err(|e| e.to_string())?
        }
    };
    request.json(&guide.as_ref().map(|guide| Guide { extent: guide.extent, document_extent: guide.document_extent, peak: guide.peak }))?;
    if let Some(guide) = guide {
        request.admit(guide.samples.len() as u64 * 16)?;
        request.bytes.extend(guide.samples.iter().flat_map(|sample| sample.map(f32::to_le_bytes)).flatten());
    }
    for tile in identity.iter().flat_map(|image| image.tiles.values()) {
        request.sized(&tile.read_compressed().await?)?;
    }
    Ok(())
}

async fn psd_request(renderer: &SnapshotRenderer, capture: &ArtworkCapture, recipe: &ExportRecipe, request: &mut ExportRequest,
    control: &CaptureControl,
) -> Result<(), ColorFeatureError> {
    request.json(&(recipe, Header::Psd))?;
    let scene = renderer.scene().clone();
    let analysis = analyze_psd_export(&scene.artwork).map_err(|e| e.to_string())?;
    let package = layer_core::package::codec::PreparedPackage::prepare_async(capture, None, control.cancellation_flag()).await?;
    let start = request.bytes.len();
    request.bytes.extend(0u64.to_le_bytes());
    package.write_async(&mut request.bytes, control.cancellation_flag()).await?;
    let written = (request.bytes.len() - start - 8) as u64;
    request.bytes[start..start + 8].copy_from_slice(&written.to_le_bytes());
    request.admit(written + 8)?;
    let size = scene.view().composition().size;
    request.reserve_pixels(size)?;
    renderer.read_scoped_async(scene.clone(), SceneScope::All, [0, 0], size, request.sink()).await?;
    for bake in &analysis.bakes {
        match crate::psd_export::bake_plan(&scene, &bake.kind)? {
            crate::psd_export::BakePlan::Empty => request.json(&None::<([i64; 2], [u32; 2])>)?,
            crate::psd_export::BakePlan::Render { scene, origin, extent } => {
                request.json(&Some((origin, extent)))?;
                request.reserve_pixels(extent)?;
                renderer.read_scoped_async(scene, SceneScope::All, origin, extent, request.sink()).await?;
            }
        }
    }
    Ok(())
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        if len > self.0.len() {
            return Err("The export request is incomplete".into());
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn sized(&mut self) -> Result<&'a [u8], String> {
        let len = u64::from_le_bytes(self.take(8)?.try_into().map_err(|_| "The export request is incomplete")?);
        self.take(usize::try_from(len).map_err(|_| "The export request is too large")?)
    }

    fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, String> {
        serde_json::from_slice(self.sized()?).map_err(|e| e.to_string())
    }

    fn pixels(&mut self, count: usize) -> Result<&'a [u8], String> {
        self.take(count.checked_mul(16).ok_or("The export request is too large")?)
    }

    fn bands(&mut self, [width, height]: [u32; 2]) -> Result<Bands<'a>, String> {
        let mut bands = Vec::new();
        let mut y = 0;
        while y < height {
            let rows = u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| "The export request is incomplete")?);
            if rows == 0 || rows > height - y {
                return Err("The export request has an invalid band".into());
            }
            bands.push((rows, self.pixels(rows as usize * width as usize)?));
            y += rows;
        }
        Ok(Bands { width, bands, guide: None })
    }
}

fn floats(bytes: &[u8]) -> Vec<[f32; 4]> {
    bytes.as_chunks::<16>().0.iter().map(|pixel| std::array::from_fn(|i| f32::from_le_bytes(pixel[i * 4..i * 4 + 4].try_into().unwrap()))).collect()
}

#[derive(Default)]
struct Bands<'a> {
    width: u32,
    bands: Vec<(u32, &'a [u8])>,
    guide: Option<Arc<LocalToneGuide>>,
}

impl OutputPixels for Bands<'_> {
    fn read_band(&mut self, y: u32) -> Result<Band, String> {
        let mut first = 0;
        for (rows, bytes) in &self.bands {
            if y < first + rows {
                let skip = (y - first) as usize * self.width as usize * 16;
                return Ok((first + rows - y, floats(&bytes[skip..])));
            }
            first += rows;
        }
        Err("Invalid source row".into())
    }
    fn local_tone_guide(&mut self) -> Result<Arc<LocalToneGuide>, String> {
        self.guide.clone().ok_or_else(|| "The local tone guide was not read back".into())
    }
}

pub fn job(request: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut input = Input(&request);
    let (recipe, header): (ExportRecipe, Header) = input.json()?;
    let mut output = Cursor::new(Vec::new());
    match header {
        Header::Raster(raster) => raster_job(*raster, &recipe, &mut input, &mut output)?,
        Header::Psd => psd_job(&recipe, &mut input, &mut output)?,
    }
    if !input.0.is_empty() {
        return Err("The drawing changed while it was exported".into());
    }
    Ok(output.into_inner())
}

fn raster_job(raster: Raster, recipe: &ExportRecipe, input: &mut Input<'_>, output: &mut Cursor<Vec<u8>>) -> Result<(), String> {
    let mut pixels = match raster.identity {
        Some(_) => Bands::default(),
        None => input.bands(raster.extent)?,
    };
    if let Some(guide) = input.json::<Option<Guide>>()? {
        pixels.guide = Some(Arc::new(LocalToneGuide {
            extent: guide.extent,
            document_extent: guide.document_extent,
            samples: floats(input.pixels(guide.extent[0] as usize * guide.extent[1] as usize)?),
            peak: guide.peak,
        }));
    }
    let identity = match raster.identity {
        Some(identity) => {
            let mut tiles = std::collections::BTreeMap::new();
            for (coordinate, id, descriptor) in identity.tiles {
                let bytes: Arc<[u8]> = input.sized()?.into();
                tiles.insert(coordinate, Arc::new(TileBlob::from_verified_resource(id, descriptor, bytes)?));
            }
            Some(Arc::new(SourceImage { extent: identity.extent, resolution: identity.resolution, interpretation: identity.interpretation, tiles }))
        }
        None => None,
    };
    let [exif, xmp, iptc] = raster.photo;
    let mut source = OutputSource {
        color: raster.color,
        extent: raster.extent,
        output_extent: raster.output_extent,
        metadata: DeliveryMetadata { resolution: raster.resolution, photo: layer_core::PhotoMetadata { exif, xmp, iptc }, policy: raster.policy },
        rendition: raster.rendition,
        identity,
        control: CaptureControl::default(),
        pixels: &mut pixels,
    };
    write_output(&mut source, output, recipe).map(drop).map_err(|e| e.diagnostic())
}

type Bake<'a> = Option<([i64; 2], Bands<'a>)>;

struct BandBaker<'a> {
    color: DocumentColor,
    size: [u32; 2],
    keys: Vec<PsdBakeKey>,
    composite: Option<Bands<'a>>,
    bakes: Vec<Option<Bake<'a>>>,
    control: CaptureControl,
}

impl BandBaker<'_> {
    fn source(&self, extent: [u32; 2], mut back: Bands<'_>) -> Result<Arc<SourceImage>, PsdExportError> {
        let depth = crate::psd_export::psd_depth(self.color.depth);
        scoped_source(extent, self.color.space, depth, &self.control, |y| back.read_band(y)).map_err(PsdExportError::Bake)
    }
}

impl PsdBaker for BandBaker<'_> {
    fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError> {
        let back = self.composite.take().ok_or_else(|| PsdExportError::Bake("The saved image was already written".into()))?;
        self.source(self.size, back)
    }

    fn bake(&mut self, request: &layer_psd::PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError> {
        let index = self.keys.iter().position(|key| *key == request.key).ok_or_else(|| PsdExportError::Bake("Unknown layer bake".into()))?;
        match self.bakes[index].take().ok_or_else(|| PsdExportError::Bake("The layer was already baked".into()))? {
            None => crate::psd_export::empty_transparent_bake(self.color, crate::psd_export::psd_depth(self.color.depth)).map_err(PsdExportError::Bake),
            Some((origin, back)) => {
                let extent = [back.width, back.bands.iter().map(|(rows, _)| rows).sum()];
                Ok(BakedLayerPixels { image: self.source(extent, back)?, origin })
            }
        }
    }
}

fn psd_job(recipe: &ExportRecipe, input: &mut Input<'_>, output: &mut Cursor<Vec<u8>>) -> Result<(), String> {
    let package: Arc<[u8]> = input.sized()?.into();
    let cancelled = AtomicBool::new(false);
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(package)).map_err(str::to_string)?;
    let artwork = match layer_core::package::codec::open(backing, layer_core::ProjectLimits::for_import(), &cancelled)? {
        layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } => artwork,
        layer_core::package::codec::OpenOutcome::Preserved { reason, .. }
        | layer_core::package::codec::OpenOutcome::RecoveredView { reason, .. }
        | layer_core::package::codec::OpenOutcome::Failure { reason, .. } => return Err(reason),
    };
    let analysis = analyze_psd_export(&artwork).map_err(|e| e.to_string())?;
    let composition = artwork.compositions.get(artwork.root).ok_or("Missing root composition")?;
    let composite = input.bands(composition.size)?;
    let mut bakes = Vec::with_capacity(analysis.bakes.len());
    for _ in &analysis.bakes {
        bakes.push(Some(match input.json::<Option<([i64; 2], [u32; 2])>>()? {
            Some((origin, extent)) => Some((origin, input.bands(extent)?)),
            None => None,
        }));
    }
    let mut baker = BandBaker {
        color: composition.color,
        size: composition.size,
        keys: analysis.bakes.iter().map(|bake| bake.key).collect(),
        composite: Some(composite),
        bakes,
        control: CaptureControl::default(),
    };
    crate::psd_export::export_psd(&artwork, &analysis, &mut baker, recipe.metadata, &cancelled, output).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{EffectApplication, EffectInstance, EffectValue, Occurrence, OccurrenceContent, bundled_effect_catalog};
    use layer_render_wgpu::WgpuRasterizer;
    use layer_ui::ExportBackground;
    use psd_format::builder::{GroupSpec, LayerSpec, MaskSpec, PsdBuilder};
    use psd_format::{PixelData, Rect, adjust};

    fn noise(width: u32, height: u32, alpha: impl Fn(u32) -> u8) -> PixelData {
        PixelData::Rgba8((0..width * height).flat_map(|i| [(i * 7 % 256) as u8, (i * 13 % 251) as u8, (i * 29 % 241) as u8, alpha(i)]).collect())
    }

    fn import(builder: &PsdBuilder) -> layer_core::Document {
        layer_psd::import_psd_bytes(&builder.to_bytes().unwrap(), "test.psd", &Default::default(), &AtomicBool::new(false)).unwrap().document
    }

    fn layered() -> layer_core::Document {
        let mut builder = PsdBuilder::new(40, 30);
        builder.push_layer(LayerSpec::new("Base", 0, 0, 40, 30, noise(40, 30, |_| 255)));
        builder.begin_group(GroupSpec::new("Group"));
        let mut masked = LayerSpec::new("Masked", 4, 3, 20, 16, noise(20, 16, |i| (i * 5 % 256) as u8));
        masked.mask = Some(MaskSpec { rect: Rect::from_xywh(6, 5, 10, 8), default_color: 0, data: (0..80).map(|i| (i * 3) as u8).collect(), disabled: false });
        builder.push_layer(masked);
        builder.end_group().unwrap();
        let mut hue = LayerSpec::new("Hue", 0, 0, 0, 0, PixelData::Rgba8(Vec::new()));
        hue.extra_blocks = vec![adjust::hue_saturation_block(15, 20, -5)];
        builder.push_layer(hue);
        builder.composite(PixelData::Rgba8(vec![255; 40 * 30 * 4]));
        let mut artwork = import(&builder).artwork;
        let mut blur = EffectInstance::new(bundled_effect_catalog().get("gaussian_blur").unwrap().program.clone());
        blur.set("sigma", EffectValue::Number(2.0)).unwrap();
        let blur = artwork.effects.insert(PortableId::random(), EffectApplication::new(blur.program, blur.values, [40, 30])).unwrap();
        let blur = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(blur), "Blur")).unwrap();
        let root = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root).unwrap().entries.insert(0, blur);
        layer_core::Document::from_artwork(artwork).unwrap()
    }

    fn photo() -> layer_core::Document {
        let interpretation = SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new([24, 20], interpretation, 1 << 20).unwrap();
        let PixelData::Rgba8(pixels) = noise(24, 20, |i| (i % 3 * 127) as u8) else { unreachable!() };
        for row in pixels.as_chunks::<{ 24 * 4 }>().0 {
            builder.push_row(row).unwrap();
        }
        layer_color::photo_project(builder.finish().unwrap(), Default::default(), "Photo".into(), layer_core::color::SampleDepth::U8).unwrap()
    }

    fn assert_worker_matches_native(document: &layer_core::Document, recipes: &[ExportRecipe]) {
        let rasterizer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let gpu = rasterizer.snapshot_gpu();
        for recipe in recipes {
            let capture = document.capture_artwork(Default::default());
            let (native, _) = crate::export::write_capture_to_bytes(&gpu, capture.clone(), recipe, Default::default()).unwrap();
            let request = pollster::block_on(request(gpu.clone(), capture, recipe.clone(), Default::default())).unwrap();
            let reserved: u64 = request.reservations.iter().map(MemoryReservation::reserved_bytes).sum();
            assert!(reserved >= 2 * request.bytes.len() as u64, "{:?} reserves the request and the worker's copy", recipe.format);
            assert!(job(request.bytes).unwrap() == native, "{:?} differs from the native export", recipe.format);
        }
    }

    #[test]
    fn gpu_worker_exports_write_the_bytes_of_native_exports() {
        let png = ExportRecipe::web_share();
        let jpeg = ExportRecipe { format: ExportFormat::Jpeg, background: ExportBackground::White, ..png.clone() };
        let psd = ExportRecipe { format: ExportFormat::Psd, ..png.clone() };
        let webp = ExportRecipe { format: ExportFormat::Webp, ..png.clone() };
        let tiff = ExportRecipe { format: ExportFormat::Tiff, ..png.clone() };
        assert_worker_matches_native(&layered(), &[png.clone(), jpeg, psd.clone(), webp, tiff]);
        let photo = photo();
        let rasterizer = WgpuRasterizer::new_native_headless(photo.composition().color).unwrap();
        let renderer = rasterizer.snapshot_gpu().capture(photo.capture_artwork(Default::default()), Default::default()).unwrap();
        assert!(renderer.identity_source().is_some(), "an untouched photo is copied exactly");
        assert_worker_matches_native(&photo, &[png, psd]);
    }
}
