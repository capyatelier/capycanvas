use layer_color::photo::{DeliveryMetadata, ExportMetadata};
use layer_core::authored::{ArtworkCapture, PortableId, Resource, SceneScope};
use layer_core::color::hdr::{LocalToneGuide, SdrRendition};
use layer_core::color::source::{SourceImage, SourceInterpretation};
use layer_core::color::{DocumentColor, PixelDescriptor};
use layer_core::raster::TileBlob;
use layer_core::{ImageResolution, MemoryBudget, MemoryReservation};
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
    svg_embed: bool,
}

#[derive(Serialize, Deserialize)]
enum Header {
    Raster(Box<Raster>),
    Psd,
}

pub struct ExportRequest {
    pub bytes: Vec<u8>,
    pub reservations: Vec<MemoryReservation>,
    budget: MemoryBudget,
}

pub struct ExportOutput {
    pub bytes: Vec<u8>,
    pub reservations: Vec<MemoryReservation>,
    pub svg_report: Option<layer_ui::SvgExportReport>,
}

impl ExportOutput {
    pub fn admit(bytes: Vec<u8>) -> Result<Self, ColorFeatureError> {
        let reservation = layer_core::MemoryBudget::process()
            .admit_import(bytes.len() as u64)
            .ok_or_else(too_large)?;
        Ok(Self { bytes, reservations: vec![reservation], svg_report: None })
    }
}

const REQUEST_AND_WORKER_COPY: u64 = 2;

impl ExportRequest {
    fn new(budget: MemoryBudget) -> Self {
        Self { bytes: Vec::new(), reservations: Vec::new(), budget }
    }

    fn admit(&mut self, bytes: u64) -> Result<(), ColorFeatureError> {
        let reservation = self.budget.admit_import(bytes.saturating_mul(REQUEST_AND_WORKER_COPY)).ok_or_else(too_large)?;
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
    let mut request = ExportRequest::new(MemoryBudget::process());
    match recipe.format {
        ExportFormat::Psd => psd_request(&renderer, &capture, &recipe, &mut request, &control).await?,
        ExportFormat::Svg => return Err(ColorFeatureError::ExportCombination),
        _ => raster_request(&mut renderer, &recipe, &mut request, false).await?,
    }
    Ok(request)
}

pub async fn export_svg<Run: AsyncFnMut(Vec<u8>) -> Result<Vec<u8>, ColorFeatureError>, Yield: AsyncFnMut()>(
    gpu: &SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, control: CaptureControl, run_job: Run, yield_turn: Yield,
) -> Result<ExportOutput, ColorFeatureError> {
    export_svg_with_budget(gpu, capture, recipe, control, &MemoryBudget::process(), run_job, yield_turn).await
}

async fn export_svg_with_budget<Run: AsyncFnMut(Vec<u8>) -> Result<Vec<u8>, ColorFeatureError>, Yield: AsyncFnMut()>(
    gpu: &SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, control: CaptureControl, budget: &MemoryBudget, mut run_job: Run, yield_turn: Yield,
) -> Result<ExportOutput, ColorFeatureError> {
    let composition = capture.composition();
    recipe.validate_for_composition(composition)?;
    let out_extent = recipe.output_extent(composition.size)?;
    let metadata = recipe.delivery_metadata_for_artwork(&capture.artwork)?;
    let scene = layer_render_wgpu::snapshot::scene_from_capture(capture).map_err(|e| e.to_string())?;
    let plan = crate::svg_export::plan_svg(scene.view(), out_extent, metadata.resolution, &recipe);
    let (embed_recipe, embed_metadata) = (crate::svg_export::embedded_png_recipe(), crate::svg_export::embedded_png_metadata());
    let (bytes, reservations, report) = crate::svg_export::emit_plan_async(&plan, &scene, &control, budget, async |picture| {
        crate::svg_export::check_cancelled(&control)?;
        let scoped_scene = crate::svg_export::scoped_picture_scene(&scene, picture.neutralize)?;
        let mut scoped = gpu.capture_scene_async(scoped_scene, SceneScope::Members(picture.members.clone().into()), control.clone()).await.map_err(|e| e.to_string())?;
        crate::svg_export::configure_picture_renderer(&mut scoped, out_extent, embed_metadata.clone())?;
        let mut req = ExportRequest::new(budget.clone());
        raster_request(&mut scoped, &embed_recipe, &mut req, true).await?;
        let encoded = run_job(req.bytes).await;
        drop(req.reservations);
        encoded
    }, yield_turn).await?;
    Ok(ExportOutput { bytes, reservations, svg_report: Some(report) })
}

async fn raster_request(renderer: &mut SnapshotRenderer, recipe: &ExportRecipe, request: &mut ExportRequest, svg_embed: bool) -> Result<(), ColorFeatureError> {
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
        svg_embed,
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

#[derive(Clone, Default)]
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
    if raster.svg_embed {
        let mut png = Vec::new();
        if source.write_visible_png(&mut png, &recipe.interpretation(), recipe.encoding, recipe.background.matte())? {
            let encoded = crate::base64::encode(&png);
            output.write_all(encoded.as_bytes()).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    write_output(&mut source, output, recipe).map(drop).map_err(|e| e.diagnostic())
}

type Bake<'a> = Option<([i64; 2], Bands<'a>)>;

struct BandBaker<'a> {
    color: DocumentColor,
    size: [u32; 2],
    keys: Vec<PsdBakeKey>,
    composite: Bands<'a>,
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
        self.source(self.size, self.composite.clone())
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
        composite,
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
        assert_worker_matches_native(&photo, &[png, psd.clone()]);
        assert_worker_matches_native(&lit_paper(), &[psd]);
    }

    fn lit_paper() -> layer_core::Document {
        let mut document = layer_core::Document::new(PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        let rough = layer_core::paper::built_in_paper("rough").unwrap().texture.clone();
        let paper = document.bottom_paper().unwrap();
        let effect = document.scene().effect_handle(paper).unwrap();
        let app = document.artwork.effects.get_mut(effect).unwrap();
        let mut instance = EffectInstance { program: app.program.clone(), values: app.values.clone() };
        instance.set("texture", EffectValue::Texture(rough)).unwrap();
        instance.set(layer_core::paper::RELIEF, EffectValue::Number(150.)).unwrap();
        app.values = instance.values;
        let (_, edit) = document.create_vector_layer_edit("Vector", vector_rect([12., 12.], [0.1, 0.7, 0.3, 1.], false), None, 0).unwrap();
        document.apply(edit).unwrap();
        document
    }

    fn svg_base_recipe() -> ExportRecipe {
        ExportRecipe::web_share().draft_canonical(layer_ui::ExportDraftAction::Format(ExportFormat::Svg)).recipe
    }

    fn vector_rect(size: [f64; 2], color: [f32; 4], stroke_profile: bool) -> layer_core::authored::vector::VectorObject {
        use layer_core::authored::vector::{Fill, ItemId, LiveShape, Paint, PaintEntry, PathItem, Record, ShapeKind, Stroke, Style, VectorObject, WidthKnot, WidthProfile};
        let shape = LiveShape { kind: ShapeKind::Rectangle { radii: [2.; 4] }, center: [size[0] / 2., size[1] / 2.], size, rotation: 0. };
        let mut entries = vec![PaintEntry::Fill(Fill {
            paint: Paint::color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, color).unwrap()),
            unknown: None,
        })];
        if stroke_profile {
            let mut stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.3, 1.]).unwrap()), 4.);
            stroke.profile = Some(Arc::new(WidthProfile::new(vec![
                WidthKnot::new(0, 0., 0.3, 0.3),
                WidthKnot::new(0, 0.5, 1., 1.),
                WidthKnot::new(0, 1., 0.3, 0.3),
            ]).unwrap()));
            entries.push(PaintEntry::Stroke(stroke));
        }
        VectorObject::from_records(vec![Record::Path(PathItem::new(ItemId(1), Arc::new(shape.geometry().unwrap()), Arc::new(Style::new(entries))))])
    }

    fn add_paint_layer(doc: &mut layer_core::Document, name: &str, extent: [u32; 2], rgba: [u8; 4]) -> layer_core::authored::OccurrenceHandle {
        let interp = SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new(extent, interp, 1 << 20).unwrap();
        let row: Vec<u8> = (0..extent[0]).flat_map(|_| rgba).collect();
        for _ in 0..extent[1] { builder.push_row(&row).unwrap(); }
        let paint = layer_core::authored::PaintSource {
            domain: extent,
            raster: Default::default(),
            base: Some(layer_core::authored::PaintBase::new(layer_core::authored::Image::new(Arc::new(builder.finish().unwrap())))),
            operations: Default::default(),
        };
        let ph = doc.artwork.paint.insert(PortableId::random(), paint).unwrap();
        let occ = doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(ph), name)).unwrap();
        let root = doc.artwork.compositions.get(doc.artwork.root).unwrap().result;
        doc.artwork.stacks.get_mut(root).unwrap().entries.insert(0, occ);
        occ
    }

    fn assert_svg_worker_matches_native(document: &layer_core::Document, recipes: &[ExportRecipe], expect_jobs: Option<usize>) {
        let rasterizer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let gpu = rasterizer.snapshot_gpu();
        let budget = MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(256 << 20), ..Default::default() });
        for recipe in recipes {
            let capture = document.capture_artwork(Default::default());
            let (native, _) = crate::export::write_capture_to_bytes(&gpu, capture.clone(), recipe, Default::default()).unwrap();
            let control = CaptureControl::with_allocation_tracking();
            let mut jobs = 0usize;
            let before_headroom = budget.import_headroom_bytes();
            let output = pollster::block_on(export_svg_with_budget(
                &gpu,
                capture,
                recipe.clone(),
                control.clone(),
                &budget,
                |bytes| {
                    jobs += 1;
                    async move { job(bytes).map_err(ColorFeatureError::from) }
                },
                || std::future::ready(()),
            ))
            .unwrap();
            assert!(output.bytes == native, "browser SVG diverged from native for {:?}", recipe);
            let reserved: u64 = output.reservations.iter().map(MemoryReservation::reserved_bytes).sum();
            assert!(reserved >= output.bytes.len() as u64, "finished SVG bytes must stay reserved ({reserved} < {})", output.bytes.len());
            if let Some(expected) = expect_jobs {
                assert_eq!(jobs, expected, "unexpected worker job count");
                if expected == 0 {
                    assert_eq!(control.allocation_peaks().unwrap().allocated_bytes, 0, "shapes-only SVG must not touch GPU");
                }
            }
            drop(output);
            assert_eq!(budget.import_headroom_bytes(), before_headroom, "all SVG reservations must release on drop");
        }
    }

    #[test]
    fn gpu_worker_svg_matches_native_export() {
        let base = svg_base_recipe();

        let mut shapes_only = layer_core::Document::new(PortableId::random(), 32, 24, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        crate::test_support::composition_mut(&mut shapes_only).blend = layer_core::BlendSpace::Perceptual;
        let (_, edit) = shapes_only.create_vector_layer_edit("Vector", vector_rect([20., 14.], [0.2, 0.5, 0.8, 1.], true), None, 0).unwrap();
        shapes_only.apply(edit).unwrap();
        assert_svg_worker_matches_native(&shapes_only, &[
            base.clone(),
            ExportRecipe { background: ExportBackground::White, ..base.clone() },
            ExportRecipe { background: ExportBackground::Black, ..base.clone() },
            ExportRecipe { resolution: layer_ui::ExportResolution::Ppi(144), ..base.clone() },
            ExportRecipe { resolution: layer_ui::ExportResolution::Omit, ..base.clone() },
            ExportRecipe { size: layer_ui::ExportSize::Fit { bounds: [16, 16], enlarge: false }, ..base.clone() },
        ], Some(0));

        let mut cm_doc = shapes_only.clone();
        crate::test_support::composition_mut(&mut cm_doc).resolution = Some(ImageResolution { unit: layer_core::ResolutionUnit::Centimetre, density: [[32, 1], [32, 1]] });
        assert_svg_worker_matches_native(&cm_doc, std::slice::from_ref(&base), Some(0));

        let mut rich = layered();
        crate::test_support::composition_mut(&mut rich).blend = layer_core::BlendSpace::Perceptual;
        let (_, edit) = rich.create_vector_layer_edit("Shape", vector_rect([18., 12.], [0.9, 0.3, 0.1, 0.8], true), None, 0).unwrap();
        rich.apply(edit).unwrap();
        let clip_base = add_paint_layer(&mut rich, "ClipBase", [40, 30], [80, 120, 200, 255]);
        let clip_top = add_paint_layer(&mut rich, "ClipTop", [40, 30], [220, 40, 90, 255]);
        rich.artwork.occurrences.get_mut(clip_top).unwrap().attachment = layer_core::Attachment::Clip;
        let _ = clip_base;
        let trans_paint = add_paint_layer(&mut rich, "TransparentPaint", [40, 30], [0, 0, 0, 0]);
        let empty_stack = rich.artwork.stacks.insert(PortableId::random(), layer_core::authored::Stack { entries: vec![trans_paint] }).unwrap();
        let empty_group = rich.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Stack(empty_stack), "EmptyGroup")).unwrap();
        let root = rich.artwork.compositions.get(rich.artwork.root).unwrap().result;
        rich.artwork.stacks.get_mut(root).unwrap().entries.retain(|h| *h != trans_paint);
        rich.artwork.stacks.get_mut(root).unwrap().entries.insert(0, empty_group);
        let add_glow = add_paint_layer(&mut rich, "AddGlow", [40, 30], [40, 90, 140, 255]);
        rich.artwork.occurrences.get_mut(add_glow).unwrap().blend = layer_core::LayerBlend::AddGlow;
        let rich = layer_core::Document::from_artwork(rich.artwork).unwrap();
        assert_svg_worker_matches_native(&rich, &[
            base.clone(),
            ExportRecipe { size: layer_ui::ExportSize::Fit { bounds: [20, 20], enlarge: false }, ..base.clone() },
        ], None);

        let mut linear = layer_core::Document::new(PortableId::random(), 24, 24, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        crate::test_support::composition_mut(&mut linear).blend = layer_core::BlendSpace::Linear;
        let top = add_paint_layer(&mut linear, "Top", [24, 24], [180, 90, 40, 255]);
        linear.artwork.occurrences.get_mut(top).unwrap().blend = layer_core::LayerBlend::Multiply;
        let linear = layer_core::Document::from_artwork(linear.artwork).unwrap();
        assert_svg_worker_matches_native(&linear, std::slice::from_ref(&base), None);

        assert_svg_worker_matches_native(&lit_paper(), std::slice::from_ref(&base), Some(1));

        let photo = photo();
        assert_svg_worker_matches_native(&photo, std::slice::from_ref(&base), Some(1));

        let hdr_interp = SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::F32,
            profile: layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut hdr_builder = layer_core::color::source::SourceBuilder::new([24, 20], hdr_interp, 1 << 20).unwrap();
        let px: [u8; 16] = [2.5f32, 0.8, 0.2, 1.0].map(f32::to_le_bytes).as_flattened().try_into().unwrap();
        let row: Vec<u8> = (0..24).flat_map(|_| px).collect();
        for _ in 0..20 { hdr_builder.push_row(&row).unwrap(); }
        let hdr = layer_color::photo_project(hdr_builder.finish().unwrap(), Default::default(), "Hdr".into(), layer_core::color::SampleDepth::F16).unwrap();
        assert_svg_worker_matches_native(&hdr, &[base], Some(1));
    }

    #[test]
    fn gpu_worker_svg_cancels_between_pictures() {
        let mut doc = layer_core::Document::new(PortableId::random(), 24, 24, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        crate::test_support::composition_mut(&mut doc).blend = layer_core::BlendSpace::Perceptual;
        add_paint_layer(&mut doc, "A", [24, 24], [200, 40, 40, 255]);
        add_paint_layer(&mut doc, "B", [24, 24], [40, 200, 40, 255]);
        add_paint_layer(&mut doc, "C", [24, 24], [40, 40, 200, 255]);
        let doc = layer_core::Document::from_artwork(doc.artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let gpu = rasterizer.snapshot_gpu();
        let budget = MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(64 << 20), ..Default::default() });
        let before = budget.import_headroom_bytes();
        let control = CaptureControl::default();
        let cancel = control.clone();
        let mut jobs = 0usize;
        let result = pollster::block_on(export_svg_with_budget(
            &gpu,
            doc.capture_artwork(Default::default()),
            svg_base_recipe(),
            control,
            &budget,
            |bytes| {
                jobs += 1;
                let res = job(bytes).map_err(ColorFeatureError::from);
                cancel.cancel();
                async move { res }
            },
            || std::future::ready(()),
        ));
        assert!(result.is_err(), "cancelled SVG export must fail");
        assert_eq!(jobs, 1, "cancel must stop after the first picture");
        assert_eq!(budget.import_headroom_bytes(), before, "cancelled export must not leak reservations");
    }

    #[test]
    fn gpu_worker_svg_refuses_when_budget_is_too_small() {
        let mut painted = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        add_paint_layer(&mut painted, "PaintA", [64, 64], [100, 150, 200, 255]);
        let top = add_paint_layer(&mut painted, "PaintB", [64, 64], [200, 80, 40, 200]);
        painted.artwork.occurrences.get_mut(top).unwrap().blend = layer_core::LayerBlend::AddGlow;
        let painted = layer_core::Document::from_artwork(painted.artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(painted.composition().color).unwrap();
        let gpu = rasterizer.snapshot_gpu();
        let budget = MemoryBudget::with_facts(Default::default());
        let _hold = budget.admit_import(budget.import_headroom_bytes() - 4096).unwrap();
        let before = budget.import_headroom_bytes();
        let err = pollster::block_on(export_svg_with_budget(
            &gpu,
            painted.capture_artwork(Default::default()),
            svg_base_recipe(),
            CaptureControl::default(),
            &budget,
            |bytes| async move { job(bytes).map_err(ColorFeatureError::from) },
            || std::future::ready(()),
        ))
        .err()
        .expect("tight budget must refuse painted SVG");
        assert_eq!(err.diagnostic(), layer_ui::DRAWING_MEMORY_EXCEEDED);
        assert_eq!(budget.import_headroom_bytes(), before);
        drop(_hold);

        let mut vec_doc = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        let (_, edit) = vec_doc.create_vector_layer_edit("Vector", vector_rect([40., 40.], [0.3, 0.5, 0.7, 1.], false), None, 0).unwrap();
        vec_doc.apply(edit).unwrap();
        let _hold = budget.admit_import(budget.import_headroom_bytes() - 64).unwrap();
        let before = budget.import_headroom_bytes();
        let err = pollster::block_on(export_svg_with_budget(
            &gpu,
            vec_doc.capture_artwork(Default::default()),
            svg_base_recipe(),
            CaptureControl::default(),
            &budget,
            |_| async { panic!("vector-only must not call worker") },
            || std::future::ready(()),
        ))
        .err()
        .expect("micro budget must refuse vector SVG");
        assert_eq!(err.diagnostic(), layer_ui::DRAWING_MEMORY_EXCEEDED);
        assert_eq!(budget.import_headroom_bytes(), before);
        drop(_hold);

        use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
        let mut big_vec = layer_core::Document::new(PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        let anchors: Vec<Anchor> = (0..10_000).map(|i| Anchor::corner([(i % 1000) as f64, (i / 1000) as f64])).collect();
        let geom = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();
        let stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.3, 1.]).unwrap()), 2.);
        let item = PathItem::new(ItemId(1), Arc::new(geom), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
        let (_, edit) = big_vec.create_vector_layer_edit("Big", VectorObject::from_records(vec![Record::Path(item)]), None, 0).unwrap();
        big_vec.apply(edit).unwrap();
        let _hold = budget.admit_import(budget.import_headroom_bytes() - 8192).unwrap();
        let before = budget.import_headroom_bytes();
        let err = pollster::block_on(export_svg_with_budget(
            &gpu,
            big_vec.capture_artwork(Default::default()),
            svg_base_recipe(),
            CaptureControl::default(),
            &budget,
            |_| async { panic!("vector-only must not call worker") },
            || std::future::ready(()),
        ))
        .err()
        .expect("8 KiB budget must refuse 10k-anchor path before allocation");
        assert_eq!(err.diagnostic(), layer_ui::DRAWING_MEMORY_EXCEEDED);
        assert_eq!(budget.import_headroom_bytes(), before);
    }

    #[test]
    fn svg_export_async_steps_stay_within_main_thread_budget() {
        use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
        let mut doc = layer_core::Document::new(PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        let anchors: Vec<Anchor> = (0..100_000).map(|i| Anchor::corner([(i % 1000) as f64, (i / 1000) as f64])).collect();
        let geom = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();
        let stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.3, 1.]).unwrap()), 2.);
        let item = PathItem::new(ItemId(1), Arc::new(geom), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
        let (_, edit) = doc.create_vector_layer_edit("BigPath", VectorObject::from_records(vec![Record::Path(item)]), None, 0).unwrap();
        doc.apply(edit).unwrap();

        let snap = doc.snapshot();
        let plan = crate::svg_export::plan_svg(snap.view(), [1000, 1000], None, &svg_base_recipe());
        let budget = MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(512 << 20), ..Default::default() });
        let mut yields = 0usize;
        let mut last = web_time::Instant::now();
        let mut max_step = std::time::Duration::ZERO;
        let (bytes, _res, _rep) = pollster::block_on(crate::svg_export::emit_plan_async(
            &plan,
            &snap,
            &CaptureControl::default(),
            &budget,
            |_| async { Ok(Vec::new()) },
            || {
                let elapsed = last.elapsed();
                if elapsed > max_step { max_step = elapsed; }
                yields += 1;
                last = web_time::Instant::now();
                std::future::ready(())
            },
        ))
        .unwrap();
        let tail = last.elapsed();
        if tail > max_step { max_step = tail; }
        eprintln!("100k anchors: {} bytes, {} yields, max_step={:.2}ms", bytes.len(), yields, max_step.as_secs_f64() * 1000.);
        assert!(yields > 0, "100k anchors must yield");
        assert!(max_step < std::time::Duration::from_millis(8), "100k anchors step exceeded 8ms: {max_step:?}");

        let mut pic_doc = layer_core::Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Empty".into(), paper: "Paper".into() });
        for i in 0..10 {
            add_paint_layer(&mut pic_doc, &format!("P{i}"), [64, 64], [10 + i as u8, 20, 30, 255]);
        }
        let pic_doc = layer_core::Document::from_artwork(pic_doc.artwork).unwrap();
        let pic_snap = pic_doc.snapshot();
        let pic_plan = crate::svg_export::plan_svg(pic_snap.view(), [64, 64], None, &svg_base_recipe());
        let mut worker_replies: std::collections::VecDeque<Vec<u8>> = (0..10).map(|_| vec![b'A'; 4 * 1024 * 1024]).collect();
        let pic_yields = std::cell::Cell::new(0usize);
        let pic_last = std::cell::Cell::new(web_time::Instant::now());
        let pic_max = std::cell::Cell::new(std::time::Duration::ZERO);
        let record_step = || {
            let elapsed = pic_last.get().elapsed();
            if elapsed > pic_max.get() { pic_max.set(elapsed); }
        };
        let (pic_bytes, _pic_res, _pic_rep) = pollster::block_on(crate::svg_export::emit_plan_async(
            &pic_plan,
            &pic_snap,
            &CaptureControl::default(),
            &budget,
            async |_| {
                record_step();
                let reply = worker_replies.pop_front().unwrap();
                pic_last.set(web_time::Instant::now());
                Ok(reply)
            },
            || {
                record_step();
                pic_yields.set(pic_yields.get() + 1);
                pic_last.set(web_time::Instant::now());
                std::future::ready(())
            },
        ))
        .unwrap();
        record_step();
        eprintln!("30MB pictures (40MB base64): {} bytes, {} yields, max_step={:.2}ms", pic_bytes.len(), pic_yields.get(), pic_max.get().as_secs_f64() * 1000.);
        assert!(pic_bytes.len() > 40 * 1024 * 1024);
        assert!(pic_max.get() < std::time::Duration::from_millis(8), "30MB pictures step exceeded 8ms: {:?}", pic_max.get());
    }
}
