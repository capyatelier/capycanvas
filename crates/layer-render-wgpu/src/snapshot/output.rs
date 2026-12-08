//! Profiled streaming output; resizing never changes native snapshot geometry.
use super::*;
use layer_core::color::RgbSpace;

impl SnapshotRenderer {
    pub fn write_gainmap(
        &mut self,
        output: impl std::io::Write,
        format: layer_color::photo::GainMapFormat,
        quality: u8,
        matte: Option<[f32; 3]>,
        clip: bool,
    ) -> Result<layer_color::OutputStatistics, String> {
        let rendition = self
            .sdr_rendition
            .ok_or("Gain-map delivery requires an HDR document")?;
        let control = self.control.clone();
        let metadata = self.output_metadata.clone();
        let guide = self.local_tone_guide()?;
        self.hdr_rows(|extent, space, read| {
            layer_color::photo::write_gainmap_rows(
                output,
                layer_color::photo::GainMapRender { extent, space, rendition, guide: &guide, matte, clip },
                format,
                layer_color::photo::GainMapEncodeOptions::from_memory_budget(quality, layer_color::photo::PhotoMemoryBudget::from_limit(layer_core::MemoryBudget::process().import_headroom_bytes())),
                &metadata,
                control.cancellation_flag(),
                read,
            )
        })
    }
    pub fn write_exr(&mut self, output: impl std::io::Write + std::io::Seek) -> Result<layer_color::OutputStatistics, String> {
        let resolution = self.output_metadata.resolution;
        self.hdr_rows(|extent, space, read| layer_color::photo::write_exr_rows(output, extent, space, resolution, read).map(|_| Default::default()))?;
        Ok(Default::default())
    }
    pub fn write_hdr_png(
        &mut self,
        output: impl std::io::Write,
        clip: bool,
    ) -> Result<layer_color::OutputStatistics, String> {
        let metadata = self.output_metadata.clone();
        self.hdr_rows(|extent, space, read| {
            layer_color::photo::write_hdr_png_rows(output, extent, space, &metadata, clip, read)
        })
    }

    pub(super) fn hdr_rows(
        &mut self,
        consume: impl FnOnce(
            [u32; 2],
            RgbSpace,
            &mut dyn FnMut(u32, &mut [[f32; 4]]) -> Result<(), String>,
        ) -> Result<layer_color::OutputStatistics, String>,
    ) -> Result<layer_color::OutputStatistics, String> {
        self.check_cancelled().map_err(|e| e.to_string())?;
        if !self.color().depth.is_float() {
            return Err("HDR delivery requires an HDR document".into());
        }
        let extent = self.output_extent;
        let source_extent = self.extent;
        let space = self.color().space;
        let control = self.control.clone();
        let mut resampler = (source_extent != extent)
            .then(|| layer_color::RowResampler::new(source_extent, extent))
            .transpose()?;
        let mut source = Rows::new(self);
        consume(extent, space, &mut |y, row| {
            control.check().map_err(|e| e.to_string())?;
            if let Some(resampler) = &mut resampler {
                resampler.read_row(y, row, &mut |y, row: &mut [[f32; 4]]| {
                    row.copy_from_slice(source.read(y)?);
                    Ok(())
                })?;
            } else {
                row.copy_from_slice(source.read(y)?);
            }
            control.output_rows.store(y + 1, Ordering::Relaxed);
            Ok(())
        })
    }

    /// The print density and photo metadata the writers embed.
    pub fn set_output_metadata(
        &mut self,
        metadata: layer_color::photo::DeliveryMetadata,
    ) -> Result<(), String> {
        if let Some(resolution) = metadata.resolution {
            resolution.validate()?;
        }
        metadata.photo.validate()?;
        self.output_metadata = metadata;
        Ok(())
    }
    pub fn set_output_extent(&mut self, extent: [u32; 2]) -> Result<(), String> {
        if extent.into_iter().any(|v| v == 0 || v > layer_core::MAX_EXTENT) {
            return Err(format!("Image dimensions must be between 1 and {} pixels", layer_core::MAX_EXTENT));
        }
        self.output_extent = extent;
        Ok(())
    }
    pub fn scene(&self) -> &Arc<SceneSnapshot> {
        &self.scene
    }
    pub fn output_extent(&self) -> [u32; 2] {
        self.output_extent
    }
    pub fn output_resolution(&self) -> Option<layer_core::ImageResolution> {
        self.output_metadata.resolution
    }
    pub fn render_scoped_png(
        &self,
        scene: Arc<SceneSnapshot>,
        scope: SceneScope,
        extent: [u32; 2],
    ) -> Result<Option<Vec<u8>>, String> {
        let gpu = self.renderer.snapshot_gpu();
        let mut scoped = gpu.capture_scene(scene, scope, self.control.clone()).map_err(|e| e.to_string())?;
        scoped.set_output_extent(extent)?;
        let target = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut has_pixels = false;
        let mut png = std::io::Cursor::new(Vec::new());
        let metadata = scoped.output_metadata.clone();
        scoped.write_rows(&target, layer_core::color::OutputEncoding::default(), None, |extent, target, row| {
            layer_color::photo::write_png_rows(&mut png, extent, target, &metadata, |y, buf| {
                row(y, buf)?;
                if !has_pixels && buf.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
                    has_pixels = true;
                }
                Ok(())
            })
        })?;
        Ok(has_pixels.then(|| png.into_inner()))
    }
    pub fn render_scoped_source(
        &self,
        scene: Arc<SceneSnapshot>,
        scope: SceneScope,
        origin: [i64; 2],
        extent: [u32; 2],
        depth: layer_core::color::SampleDepth,
    ) -> Result<Arc<layer_core::color::source::SourceImage>, String> {
        let gpu = self.renderer.snapshot_gpu();
        let mut scoped = gpu
            .capture_scene(scene, scope, self.control.clone())
            .map_err(|e| e.to_string())?;
        if origin != [0, 0] || extent != scoped.extent() {
            scoped
                .capture_window(origin, extent)
                .map_err(|e| e.to_string())?;
        }
        let space = scoped.color().space;
        let out_depth = match depth {
            layer_core::color::SampleDepth::U8 => layer_core::color::SampleDepth::U8,
            layer_core::color::SampleDepth::U16 => layer_core::color::SampleDepth::U16,
            layer_core::color::SampleDepth::F16 | layer_core::color::SampleDepth::F32 => {
                layer_core::color::SampleDepth::F32
            }
        };
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: out_depth,
            profile: layer_core::color::ColorProfile::Builtin(space),
            profile_assumed: false,
        };
        let pixel_bytes = interpretation.pixel_bytes();
        let tile = layer_core::raster::TILE_SIZE;
        let max_tile_bytes =
            layer_core::raster::TileBlob::max_compressed_len(interpretation.descriptor())
                .ok_or_else(|| "Baked image descriptor is unsupported".to_string())?;
        let max_bytes = (extent[0].div_ceil(tile) as usize)
            .checked_mul(extent[1].div_ceil(tile) as usize)
            .and_then(|t| t.checked_mul(max_tile_bytes))
            .ok_or_else(|| "Baked image dimensions overflow".to_string())?;
        let mut builder =
            layer_core::color::source::SourceBuilder::new(extent, interpretation, max_bytes)?;
        let width = extent[0] as usize;
        let mut row_bytes = vec![0u8; width * pixel_bytes];
        let mut y = 0u32;
        while y < extent[1] {
            self.control.check().map_err(|e| e.to_string())?;
            let (rows, pixels) = scoped.read_band(y).map_err(|e| e.to_string())?;
            for row in pixels.chunks_exact(width) {
                match out_depth {
                    layer_core::color::SampleDepth::U8 => {
                        for (x, px) in row.iter().enumerate() {
                            let a = if px[3].is_finite() { px[3].clamp(0.0, 1.0) } else { 0.0 };
                            let rgb = if a > 0.0 {
                                [px[0] / a, px[1] / a, px[2] / a]
                            } else {
                                [0.0; 3]
                            };
                            let o = x * 4;
                            for c in 0..3 {
                                let v = if rgb[c].is_finite() { rgb[c] } else { 0.0 };
                                let enc = space.encode(f64::from(v)).clamp(0.0, 1.0);
                                row_bytes[o + c] = (enc * 255.0).round() as u8;
                            }
                            row_bytes[o + 3] = (a * 255.0).round() as u8;
                        }
                    }
                    layer_core::color::SampleDepth::U16 => {
                        for (x, px) in row.iter().enumerate() {
                            let a = if px[3].is_finite() { px[3].clamp(0.0, 1.0) } else { 0.0 };
                            let rgb = if a > 0.0 {
                                [px[0] / a, px[1] / a, px[2] / a]
                            } else {
                                [0.0; 3]
                            };
                            let o = x * 8;
                            for c in 0..3 {
                                let v = if rgb[c].is_finite() { rgb[c] } else { 0.0 };
                                let enc = space.encode(f64::from(v)).clamp(0.0, 1.0);
                                let q = (enc * 65535.0).round() as u16;
                                row_bytes[o + c * 2..o + c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                            }
                            let qa = (a * 65535.0).round() as u16;
                            row_bytes[o + 6..o + 8].copy_from_slice(&qa.to_le_bytes());
                        }
                    }
                    layer_core::color::SampleDepth::F16 | layer_core::color::SampleDepth::F32 => {
                        for (x, px) in row.iter().enumerate() {
                            let a = if px[3].is_finite() { px[3].clamp(0.0, 1.0) } else { 0.0 };
                            let rgb = if a > 0.0 {
                                [px[0] / a, px[1] / a, px[2] / a]
                            } else {
                                [0.0; 3]
                            };
                            let o = x * 16;
                            for c in 0..3 {
                                let v = if rgb[c].is_finite() { rgb[c] } else { 0.0 };
                                row_bytes[o + c * 4..o + c * 4 + 4].copy_from_slice(&v.to_le_bytes());
                            }
                            row_bytes[o + 12..o + 16].copy_from_slice(&a.to_le_bytes());
                        }
                    }
                }
                builder.push_row(&row_bytes)?;
            }
            y += rows;
        }
        Ok(Arc::new(builder.finish()?))
    }
    /// Profiled output writes a copy. Callers publish their temporary file only
    /// after success; cancellation, codec or capture failure may leave it partial.
    pub fn write_png(
        &mut self,
        output: impl std::io::Write,
        target: &SourceInterpretation,
        options: layer_core::color::OutputEncoding,
        matte: Option<[f32; 3]>,
    ) -> Result<layer_color::OutputStatistics, String> {
        let metadata = self.output_metadata.clone();
        self.write_rows(target, options, matte, |extent, target, row| {
            layer_color::photo::write_png_rows(output, extent, target, &metadata, row)
        })
    }
    pub fn write_tiff(
        &mut self,
        output: impl std::io::Write + std::io::Seek,
        target: &SourceInterpretation,
        options: layer_core::color::OutputEncoding,
        matte: Option<[f32; 3]>,
    ) -> Result<layer_color::OutputStatistics, String> {
        let metadata = self.output_metadata.clone();
        self.write_rows(target, options, matte, |extent, target, row| {
            layer_color::photo::write_tiff_rows(output, extent, target, &metadata, row)
        })
    }
    pub fn write_jpeg(
        &mut self,
        output: impl std::io::Write,
        target: &SourceInterpretation,
        options: layer_core::color::OutputEncoding,
        matte: [f32; 3],
        quality: u8,
    ) -> Result<layer_color::OutputStatistics, String> {
        let metadata = self.output_metadata.clone();
        self.write_rows(target, options, Some(matte), |extent, target, row| {
            layer_color::photo::write_jpeg_rows(
                output,
                extent,
                target,
                &metadata,
                layer_color::photo::JpegEncodeOptions::from_memory_budget(
                    quality,
                    layer_color::photo::PhotoMemoryBudget::from_limit(layer_core::MemoryBudget::process().import_headroom_bytes()),
                ),
                row,
            )
        })
    }
    pub fn write_webp(
        &mut self,
        output: impl std::io::Write,
        target: &SourceInterpretation,
        options: layer_core::color::OutputEncoding,
        matte: Option<[f32; 3]>,
    ) -> Result<layer_color::OutputStatistics, String> {
        let metadata = self.output_metadata.clone();
        self.write_rows(target, options, matte, |extent, target, row| {
            layer_color::photo::write_webp_rows(
                output,
                extent,
                target,
                &metadata,
                layer_color::photo::PhotoMemoryBudget::from_limit(layer_core::MemoryBudget::process().import_headroom_bytes()).encode_bytes,
                row,
            )
        })
    }
    pub(super) fn write_rows(
        &mut self,
        target: &SourceInterpretation,
        options: layer_core::color::OutputEncoding,
        matte: Option<[f32; 3]>,
        write: impl FnOnce(
            [u32; 2],
            &SourceInterpretation,
            &mut dyn FnMut(u32, &mut [u8]) -> Result<(), String>,
        ) -> Result<(), String>,
    ) -> Result<layer_color::OutputStatistics, String> {
        self.check_cancelled().map_err(|e| e.to_string())?;
        self.control.output_rows.store(0, Ordering::Relaxed);
        let encoder = layer_color::WorkingEncoder::new(self.color().space, target, options)?;
        let extent = self.output_extent;
        if let Some(source) = self.output_source(extent, target, options, matte) {
            // Preserve exact integer samples, including hidden straight RGB,
            // when delivery does not require compositing or color conversion.
            let mut rows = source.rows();
            write(extent, encoder.interpretation(), &mut |y, row| {
                self.check_cancelled().map_err(|e| e.to_string())?;
                rows.read(y, row)?;
                self.control.output_rows.store(y + 1, Ordering::Relaxed);
                Ok(())
            })?;
            return Ok(Default::default());
        }
        let source_extent = self.extent;
        let working = self.color().space;
        let control = self.control.clone();
        let rendition = if target.depth.is_float() {
            None
        } else {
            self.sdr_rendition
        };
        let guide = if rendition.is_some() {
            Some(self.local_tone_guide()?)
        } else {
            None
        };
        let mut source = Rows::new(self);
        layer_color::encode_working_rows_with_guide(
            working,
            source_extent,
            extent,
            layer_color::WorkingRowsOptions { target, encoding: options, matte, rendition, guide: guide.as_deref() },
            |y, row| {
                control.check().map_err(|e| e.to_string())?;
                row.copy_from_slice(source.read(y)?);
                Ok(())
            },
            |extent, target, read| {
                write(extent, target, &mut |y, row| {
                    control.check().map_err(|e| e.to_string())?;
                    read(y, row)?;
                    control.output_rows.store(y + 1, Ordering::Relaxed);
                    Ok(())
                })
            },
        )
    }
}

/// Bounded source bands amortize tile composition and GPU mappings while the
/// resampler retains only four filtered rows. Never a full document readback.
pub(super) struct Rows<'a> {
    renderer: &'a mut SnapshotRenderer,
    band: Vec<[f32; 4]>,
    first: u32,
    end: u32,
}
impl<'a> Rows<'a> {
    pub(super) fn new(renderer: &'a mut SnapshotRenderer) -> Self {
        Self {
            renderer,
            band: Vec::new(),
            first: 0,
            end: 0,
        }
    }
    pub(super) fn read(&mut self, y: u32) -> Result<&[[f32; 4]], String> {
        self.renderer.check_cancelled().map_err(|e| e.to_string())?;
        let [width, height] = self.renderer.extent;
        if y >= height {
            return Err("Invalid source row".into());
        }
        if y < self.first || y >= self.end {
            self.band = Vec::new();
            self.first = y;
            let (rows, band) = self.renderer.read_band(y).map_err(|e| e.to_string())?;
            self.end = y + rows;
            self.band = band;
        }
        let start = (y - self.first) as usize * width as usize;
        Ok(&self.band[start..start + width as usize])
    }
}
