use crate::{
    BakedLayerPixels, ExportChangeItem, ExportChangeKind, ExportReport, PSD_MAX_FILE_BYTES,
    PsdBakeKey, PsdBakeKind, PsdBakeRequest, PsdBaker, PsdExportError, PsdExportOptions,
    PsdImportLimits, analyze_psd_export, export_psd_bytes, export_psd_to_writer, import_psd_bytes,
};
use layer_color::photo::{ExportMetadata, MetadataKeep};
use layer_core::{
    Affine, Artwork, Attachment, BlendSpace, ColorMixSpace, CoverageSource, EffectApplication, EffectInstance,
    EffectValue, GradientDefinition, GradientStop, Guides, ImageResolution, LayerBlend, Lut3d,
    MaskUse, Occurrence, OccurrenceContent, PaintSource, Point, PortableId, ResolutionUnit,
    Ruler, RulerGeometry, SavedSelection, Selection, SelectionPixels, SelectionShape, Stack,
    bundled_effect_catalog,
    color::{
        ColorProfile, ColorReduction, DocumentColor, RgbColor, RgbSpace, SampleDepth, f16,
        source::{SourceBuilder, SourceChannels, SourceImage, SourceInterpretation},
    },
    raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey},
};
use psd_format::{PsdFile, Version, resources::ids as res_ids};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};

pub(crate) struct PsdBakedAssets {
    pub(crate) composite: Arc<SourceImage>,
    pub(crate) layers: BTreeMap<PsdBakeKey, BakedLayerPixels>,
}

impl PsdBaker for PsdBakedAssets {
    fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError> {
        Ok(self.composite.clone())
    }

    fn bake(&mut self, request: &PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError> {
        self.layers.get(&request.key).cloned().ok_or(PsdExportError::MissingBake)
    }
}

pub(crate) fn solid_source_image(
    extent: [u32; 2],
    space: RgbSpace,
    depth: SampleDepth,
    rgba_f32: [f32; 4],
) -> Arc<SourceImage> {
    let interp = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth,
        profile: ColorProfile::Builtin(space),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new(extent, interp, 64 * 1024 * 1024).unwrap();
    let bpp = depth.bytes() * 4;
    let mut row = vec![0u8; extent[0] as usize * bpp];
    for x in 0..extent[0] as usize {
        let o = x * bpp;
        match depth {
            SampleDepth::U8 => {
                for c in 0..4 {
                    row[o + c] = (rgba_f32[c].clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            SampleDepth::U16 => {
                for c in 0..4 {
                    let q = (rgba_f32[c].clamp(0.0, 1.0) * 65535.0).round() as u16;
                    row[o + c * 2..o + c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                }
            }
            SampleDepth::F16 => {
                for c in 0..4 {
                    let bits = f16::from_f32(rgba_f32[c]).to_bits();
                    row[o + c * 2..o + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                }
            }
            SampleDepth::F32 => {
                for c in 0..4 {
                    row[o + c * 4..o + c * 4 + 4].copy_from_slice(&rgba_f32[c].to_le_bytes());
                }
            }
        }
    }
    for _ in 0..extent[1] {
        builder.push_row(&row).unwrap();
    }
    Arc::new(builder.finish().unwrap())
}

fn solid_paint_source(
    domain: [u32; 2],
    color: DocumentColor,
    rgba_f32: [f32; 4],
) -> PaintSource {
    let desc = color.paint_descriptor();
    let bpp = desc.bytes_per_pixel().unwrap();
    let tile_sz = TILE_SIZE as usize;
    let mut tile_buf = vec![0u8; tile_sz * tile_sz * bpp];
    for y in 0..domain[1].min(TILE_SIZE) as usize {
        for x in 0..domain[0].min(TILE_SIZE) as usize {
            let o = (y * tile_sz + x) * bpp;
            match color.depth {
                SampleDepth::U8 => {
                    for c in 0..4 {
                        tile_buf[o + c] = (rgba_f32[c].clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
                SampleDepth::U16 => {
                    for c in 0..4 {
                        let q = (rgba_f32[c].clamp(0.0, 1.0) * 65535.0).round() as u16;
                        tile_buf[o + c * 2..o + c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                    }
                }
                SampleDepth::F16 => {
                    for c in 0..4 {
                        let bits = f16::from_f32(rgba_f32[c]).to_bits();
                        tile_buf[o + c * 2..o + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                    }
                }
                SampleDepth::F32 => {
                    for c in 0..4 {
                        tile_buf[o + c * 4..o + c * 4 + 4]
                            .copy_from_slice(&rgba_f32[c].to_le_bytes());
                    }
                }
            }
        }
    }
    let blob = TileBlob::encode(desc, &tile_buf).unwrap();
    let mut raster = RasterData::default();
    raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        },
        RasterTile::backed(blob),
    );
    PaintSource {
        domain,
        raster: RasterRevision::backed(raster),
        base: None,
        operations: Arc::default(),
    }
}

fn new_fx(id: &str) -> EffectInstance {
    let entry = bundled_effect_catalog().get(id).expect("bundled effect");
    EffectInstance::new(entry.program())
}

#[test]
fn roundtrip_8bit_16bit_32bit_and_f16_promotion_and_metadata() {
    for (space, depth, blend, pixel, expect_f16, expect_linear) in [
        (
            RgbSpace::Srgb,
            SampleDepth::U8,
            BlendSpace::Perceptual,
            [0.8, 0.4, 0.2, 0.5],
            false,
            false,
        ),
        (
            RgbSpace::Srgb,
            SampleDepth::U8,
            BlendSpace::Linear,
            [0.8, 0.4, 0.2, 1.0],
            false,
            true,
        ),
        (
            RgbSpace::DisplayP3,
            SampleDepth::U16,
            BlendSpace::Perceptual,
            [0.9, 0.3, 0.1, 0.75],
            false,
            false,
        ),
        (
            RgbSpace::ProPhoto,
            SampleDepth::F16,
            BlendSpace::Linear,
            [4.5, 1.25, 0.5, 1.0],
            true,
            false,
        ),
        (
            RgbSpace::Srgb,
            SampleDepth::F32,
            BlendSpace::Linear,
            [120_000.0, 2.5, 0.25, 0.5],
            false,
            false,
        ),
    ] {
        let mut artwork = Artwork::new([8, 8]).unwrap();
        let doc_color = DocumentColor { space, depth };
        {
            let comp = artwork.compositions.get_mut(artwork.root).unwrap();
            comp.color = doc_color;
            comp.blend = blend;
            comp.resolution = Some(ImageResolution {
                unit: ResolutionUnit::Inch,
                density: [[300, 1], [300, 1]],
            });
        }
        artwork
            .guides
            .insert(
                PortableId::random(),
                Guides {
                    rulers: vec![
                        Ruler::new(
                            PortableId::random(),
                            RulerGeometry::Straight {
                                start: Point { x: 4.0, y: 0.0 },
                                end: Point { x: 4.0, y: 8.0 },
                                parallel: false,
                            },
                        ),
                        Ruler::new(
                            PortableId::random(),
                            RulerGeometry::Straight {
                                start: Point { x: 0.0, y: 3.0 },
                                end: Point { x: 8.0, y: 3.0 },
                                parallel: false,
                            },
                        ),
                    ],
                },
            )
            .unwrap();
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator><rdf:Seq><rdf:li>Tester</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta>"#.to_vec();
        artwork.metadata = Arc::new(layer_color::photo::collect_metadata_blocks(
            None,
            Some(xmp),
            Some(vec![1, 2, 3]),
        ));

        let paint = solid_paint_source([4, 4], doc_color, pixel);
        let ph = artwork.paint.insert(PortableId::random(), paint).unwrap();
        let mut occ = Occurrence::new(OccurrenceContent::Paint(ph), "Hero");
        occ.offset = [-2, 3];
        occ.opacity = 0.75;
        occ.alpha_locked = true;
        occ.locked = true;
        let oh = artwork.occurrences.insert(PortableId::random(), occ).unwrap();
        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![oh];

        let analysis = analyze_psd_export(&artwork).unwrap();
        assert_eq!(
            analysis
                .report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::Float16PromotedTo32),
            expect_f16
        );
        assert_eq!(
            analysis
                .report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::LinearBlendSpace),
            expect_linear
        );
        assert!(analysis.bakes.is_empty());

        let mut bakes = PsdBakedAssets {
            composite: solid_source_image([8, 8], space, depth, pixel),
            layers: BTreeMap::new(),
        };
        let (bytes, report) = export_psd_bytes(
            &artwork,
            &analysis,
            &mut bakes,
            &PsdExportOptions {
                metadata_policy: ExportMetadata {
                    keep: MetadataKeep::All,
                    remove_location: false,
                },
                force_psb: false,
                memory_budget: None,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(!report.use_psb);

        let parsed = PsdFile::from_bytes(&bytes).unwrap();
        assert!(parsed.resource(res_ids::XMP).is_some());
        assert!(parsed.resource(1028).is_none());
        if depth == SampleDepth::U16 && pixel[3] < 1.0 {
            assert!(parsed.global_blocks.iter().any(|b| &b.key == b"Mt16"));
        }
        if matches!(depth, SampleDepth::F16 | SampleDepth::F32) {
            assert!(!parsed.color_mode_data.is_empty());
        }

        let imported = import_psd_bytes(
            &bytes,
            "roundtrip.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(imported.report.is_clean(), "{:?}", imported.report.items);
        let expected_depth = match depth {
            SampleDepth::F16 => SampleDepth::F32,
            other => other,
        };
        assert_eq!(imported.document.composition().color.space, space);
        assert_eq!(imported.document.composition().color.depth, expected_depth);
        assert_eq!(
            imported.document.composition().resolution.unwrap().density,
            [[300, 1], [300, 1]]
        );
        assert_eq!(
            imported
                .document
                .artwork
                .guides
                .iter()
                .next()
                .unwrap()
                .2
                .rulers
                .len(),
            2
        );
        let iroot = imported
            .document
            .artwork
            .stacks
            .get(imported.document.composition().result)
            .unwrap();
        let iocc = imported
            .document
            .artwork
            .occurrences
            .get(iroot.entries[0])
            .unwrap();
        assert_eq!(iocc.name.as_ref(), "Hero");
        assert_eq!(iocc.offset, [-2, 3]);
        assert!((iocc.opacity - 0.75).abs() < 0.01);
        assert!(iocc.locked);
        assert!(iocc.alpha_locked);

        if depth == SampleDepth::F32 {
            let OccurrenceContent::Paint(iph) = iocc.content else {
                panic!("expected paint");
            };
            let ipaint = imported.document.artwork.paint.get(iph).unwrap();
            let idata = ipaint.raster.try_data().unwrap().unwrap();
            let raw = idata
                .tiles
                .get(&TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [0, 0],
                })
                .unwrap()
                .wait_backing()
                .unwrap()
                .decode_on_worker()
                .unwrap();
            let r = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            assert!((r - 120_000.0).abs() < 1.0, "expected 120000.0, got {r}");
        }

        let (stripped_bytes, _) = export_psd_bytes(
            &artwork,
            &analysis,
            &mut bakes,
            &PsdExportOptions {
                metadata_policy: ExportMetadata {
                    keep: MetadataKeep::None,
                    remove_location: false,
                },
                force_psb: false,
                memory_budget: None,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let parsed_stripped = PsdFile::from_bytes(&stripped_bytes).unwrap();
        assert!(parsed_stripped.resource(res_ids::XMP).is_none());
    }
}

#[test]
fn roundtrip_blends_groups_passthrough_clipping_and_inverted_masks() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

    let mut child_entries = Vec::new();
    let blends = [
        LayerBlend::Normal,
        LayerBlend::Multiply,
        LayerBlend::Screen,
        LayerBlend::Overlay,
        LayerBlend::ColorDodge,
        LayerBlend::LinearBurn,
        LayerBlend::SoftLight,
        LayerBlend::Difference,
        LayerBlend::Hue,
        LayerBlend::Luminosity,
        LayerBlend::DarkerColor,
        LayerBlend::LighterColor,
    ];
    for (idx, blend) in blends.into_iter().enumerate() {
        let p = solid_paint_source([4, 4], doc_color, [0.5, 0.25, 0.75, 1.0]);
        let ph = artwork.paint.insert(PortableId::random(), p).unwrap();
        let mut occ = Occurrence::new(OccurrenceContent::Paint(ph), format!("B{idx}"));
        occ.blend = blend;
        if idx == 1 {
            occ.attachment = Attachment::Clip;
        }
        let oh = artwork.occurrences.insert(PortableId::random(), occ).unwrap();
        child_entries.push(oh);
    }
    child_entries.reverse();

    let group_stack = artwork
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: child_entries,
            },
        )
        .unwrap();
    let mut group_occ = Occurrence::new(OccurrenceContent::Stack(group_stack), "PassGroup");
    group_occ.blend = LayerBlend::PassThrough;
    let group_h = artwork
        .occurrences
        .insert(PortableId::random(), group_occ)
        .unwrap();

    let mask_desc = doc_color.coverage_descriptor();
    let mut mask_tile = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize];
    for y in 0..4usize {
        for x in 0..4usize {
            mask_tile[y * TILE_SIZE as usize + x] = 255;
        }
    }
    let mut mask_raster = RasterData::default();
    mask_raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Mask,
            coordinate: [0, 0],
        },
        RasterTile::backed(TileBlob::encode(mask_desc, &mask_tile).unwrap()),
    );
    let cov_h = artwork
        .coverage
        .insert(
            PortableId::random(),
            CoverageSource {
                domain: [8, 8],
                raster: RasterRevision::backed(mask_raster),
                default_coverage: 0.0,
                operations: Arc::default(),
            },
        )
        .unwrap();

    let masked_p = solid_paint_source([8, 8], doc_color, [1.0, 0.0, 0.0, 1.0]);
    let masked_ph = artwork.paint.insert(PortableId::random(), masked_p).unwrap();
    let mut masked_occ = Occurrence::new(OccurrenceContent::Paint(masked_ph), "InvertedMask");
    masked_occ.mask = Some(MaskUse {
        source: cov_h,
        enabled: true,
        linked: false,
        inverted: true,
        offset: [0, 0],
    });
    let masked_h = artwork
        .occurrences
        .insert(PortableId::random(), masked_occ)
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![masked_h, group_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    assert_eq!(analysis.report.items.len(), 1);
    assert_eq!(
        analysis.report.items[0].kind,
        ExportChangeKind::MaskInversionBaked
    );
    assert_eq!(
        analysis.report.items[0].layer_name.as_deref(),
        Some("InvertedMask")
    );
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let imported = import_psd_bytes(
        &bytes,
        "groups.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(imported.report.is_clean(), "{:?}", imported.report.items);
    let iroot = imported
        .document
        .artwork
        .stacks
        .get(imported.document.composition().result)
        .unwrap();
    assert_eq!(iroot.entries.len(), 2);

    let imasked = imported
        .document
        .artwork
        .occurrences
        .get(iroot.entries[0])
        .unwrap();
    let imask = imasked.mask.as_ref().unwrap();
    assert!(imask.enabled);
    assert!(!imask.linked);
    assert!(!imask.inverted);
    let icov = imported.document.artwork.coverage.get(imask.source).unwrap();
    assert!((icov.default_coverage - 1.0).abs() < 1e-3);

    let igroup = imported
        .document
        .artwork
        .occurrences
        .get(iroot.entries[1])
        .unwrap();
    assert_eq!(igroup.blend, LayerBlend::PassThrough);
    let OccurrenceContent::Stack(istack_h) = igroup.content else {
        panic!("expected stack");
    };
    let istack = imported.document.artwork.stacks.get(istack_h).unwrap();
    let kept: Vec<_> = istack.entries.iter().rev().map(|h| imported.document.artwork.occurrences.get(*h).unwrap().blend).collect();
    assert_eq!(kept, blends);
    let clipped_occ = imported
        .document
        .artwork
        .occurrences
        .get(istack.entries[10])
        .unwrap();
    assert_eq!(clipped_occ.attachment, Attachment::Clip);
    assert_eq!(clipped_occ.blend, LayerBlend::Multiply);
}

#[test]
fn roundtrip_all_16_adjustments_and_solid_and_gradient_fills() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let space = RgbSpace::Srgb;

    let mut fx_levels = new_fx("levels");
    fx_levels.set("black", EffectValue::Number(0.1)).unwrap();
    fx_levels.set("gamma", EffectValue::Number(1.2)).unwrap();

    let mut fx_curves = new_fx("curves");
    fx_curves
        .set("rgb", EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.65], [1.0, 1.0]]))
        .unwrap();

    let mut fx_bc = new_fx("brightness_contrast");
    fx_bc.set("brightness", EffectValue::Number(20.0)).unwrap();
    fx_bc.set("contrast", EffectValue::Number(10.0)).unwrap();

    let mut fx_exp = new_fx("exposure");
    fx_exp.set("exposure", EffectValue::Number(0.75)).unwrap();

    let mut fx_vib = new_fx("vibrance");
    fx_vib.set("vibrance", EffectValue::Number(35.0)).unwrap();

    let mut fx_hue = new_fx("hue_saturation");
    fx_hue.set("hue", EffectValue::Number(15.0)).unwrap();
    fx_hue.set("saturation", EffectValue::Number(25.0)).unwrap();

    let mut fx_bal = new_fx("color_balance");
    fx_bal.set("midtones_red", EffectValue::Number(18.0)).unwrap();

    let mut fx_bw = new_fx("black_white");
    fx_bw.set("reds", EffectValue::Number(60.0)).unwrap();

    let mut fx_pf = new_fx("photo_filter");
    fx_pf.set("density", EffectValue::Number(40.0)).unwrap();

    let mut fx_mixr = new_fx("channel_mixer");
    fx_mixr.set("monochrome", EffectValue::Toggle(true)).unwrap();

    let cube = b"TITLE \"Id\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    let lut = Arc::new(Lut3d::parse_cube_named(cube, "Id").unwrap());
    let mut fx_lut = new_fx("color_lookup");
    fx_lut.set("resource", EffectValue::Lut3d(Some(lut))).unwrap();
    fx_lut.set_choice("color_space", space.id()).unwrap();

    let fx_inv = new_fx("invert");

    let mut fx_post = new_fx("posterize");
    fx_post.set("levels", EffectValue::Number(6.0)).unwrap();

    let mut fx_thrs = new_fx("threshold");
    fx_thrs.set("threshold", EffectValue::Number(0.5)).unwrap();

    let grad = GradientDefinition::new(vec![
        GradientStop {
            position: 0.0,
            color: RgbColor::new(space, [0.0, 0.0, 0.0, 1.0]).unwrap(),
        },
        GradientStop {
            position: 1.0,
            color: RgbColor::new(space, [1.0, 0.5, 0.0, 1.0]).unwrap(),
        },
    ]);
    let mut fx_grdm = new_fx("gradient_map");
    fx_grdm.set("gradient", EffectValue::Gradient(grad.clone())).unwrap();

    let mut fx_selc = new_fx("selective_color");
    fx_selc.set("reds_cyan", EffectValue::Number(25.0)).unwrap();

    let mut fx_soco = new_fx("solid_color");
    fx_soco
        .set(
            "color",
            EffectValue::Color(RgbColor::new(space, [0.2, 0.6, 0.9, 1.0]).unwrap()),
        )
        .unwrap();

    let mut fx_gdfl = new_fx("gradient_fill");
    fx_gdfl.set_choice("style", "linear").unwrap();
    fx_gdfl.set("angle", EffectValue::Number(45.0)).unwrap();
    fx_gdfl.set("scale", EffectValue::Number(100.0)).unwrap();
    fx_gdfl.set("gradient", EffectValue::Gradient(grad)).unwrap();

    let instances = [
        ("Levels", fx_levels),
        ("Curves", fx_curves),
        ("BC", fx_bc),
        ("Exposure", fx_exp),
        ("Vibrance", fx_vib),
        ("HueSat", fx_hue),
        ("ColorBal", fx_bal),
        ("BlackWhite", fx_bw),
        ("PhotoFilter", fx_pf),
        ("ChannelMixer", fx_mixr),
        ("ColorLookup", fx_lut),
        ("Invert", fx_inv),
        ("Posterize", fx_post),
        ("Threshold", fx_thrs),
        ("GradMap", fx_grdm),
        ("SelColor", fx_selc),
        ("Solid", fx_soco),
        ("GradFill", fx_gdfl),
    ];

    let mut entries = Vec::new();
    for (name, inst) in instances {
        let app = EffectApplication::new(inst.program, inst.values, [8, 8]);
        let eh = artwork.effects.insert(PortableId::random(), app).unwrap();
        let oh = artwork
            .occurrences
            .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(eh), name))
            .unwrap();
        entries.push(oh);
    }
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;

    let analysis = analyze_psd_export(&artwork).unwrap();
    let kinds: Vec<_> = analysis.report.items.iter().map(|i| &i.kind).collect();
    assert!(kinds.contains(&&ExportChangeKind::CloseMatchCurves));
    assert!(kinds.contains(&&ExportChangeKind::CloseMatchHueSaturation));
    assert!(kinds.contains(&&ExportChangeKind::CloseMatchBrightnessContrast));
    assert!(kinds.contains(&&ExportChangeKind::CloseMatchPosterize));
    assert!(kinds.contains(&&ExportChangeKind::CloseMatchThreshold));
    assert_eq!(analysis.bakes.len(), 1);

    let mut layer_bakes = BTreeMap::new();
    for req in &analysis.bakes {
        layer_bakes.insert(
            req.key,
            BakedLayerPixels {
                image: solid_source_image([8, 8], space, SampleDepth::U8, [0.5, 0.25, 0.1, 1.0]),
                origin: [0, 0],
            },
        );
    }
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], space, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]),
        layers: layer_bakes,
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let imported = import_psd_bytes(
        &bytes,
        "adjustments.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!imported.report.has_not_imported(), "{:?}", imported.report.items);
    let iroot = imported
        .document
        .artwork
        .stacks
        .get(imported.document.composition().result)
        .unwrap();
    assert_eq!(iroot.entries.len(), 18);
    for &h in &iroot.entries {
        let occ = imported.document.artwork.occurrences.get(h).unwrap();
        assert!(
            matches!(occ.content, OccurrenceContent::Effect(_)),
            "layer {} was not imported as effect",
            occ.name
        );
    }
}

#[test]
fn non_psd_filters_wrap_originals_hidden_and_attached_filters_merge() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

    let base_ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], doc_color, [0.2, 0.4, 0.8, 1.0]),
        )
        .unwrap();
    let base_h = artwork
        .occurrences
        .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(base_ph), "Base"))
        .unwrap();

    let blur_inst = new_fx("gaussian_blur");
    let blur_app = EffectApplication::new(blur_inst.program, blur_inst.values, [8, 8]);
    let attached_eh = artwork
        .effects
        .insert(PortableId::random(), blur_app.clone())
        .unwrap();
    let mut attached_occ = Occurrence::new(OccurrenceContent::Effect(attached_eh), "BlurOnBase");
    attached_occ.attachment = Attachment::Effect;
    let attached_h = artwork
        .occurrences
        .insert(PortableId::random(), attached_occ)
        .unwrap();

    let unattached_eh = artwork.effects.insert(PortableId::random(), blur_app).unwrap();
    let unattached_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(unattached_eh), "GlobalBlur"),
        )
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries =
        vec![unattached_h, attached_h, base_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    assert!(analysis.report.items.iter().any(|i| matches!(
        i.kind,
        ExportChangeKind::FilterMergedIntoLayer { ref effect_id, .. } if effect_id == "gaussian_blur"
    )));
    assert!(analysis.report.items.iter().any(|i| matches!(
        i.kind,
        ExportChangeKind::FilterMergedWithBelow { ref effect_id, .. } if effect_id == "gaussian_blur"
    )));
    assert!(analysis.bakes.iter().any(|b| matches!(
        b.kind,
        PsdBakeKind::LayerWithAttached { owner, .. } if owner == base_h
    )));
    assert!(analysis.bakes.iter().any(|b| matches!(
        b.kind,
        PsdBakeKind::StackPrefix { through, .. } if through == unattached_h
    )));

    let mut layer_bakes = BTreeMap::new();
    for req in &analysis.bakes {
        layer_bakes.insert(
            req.key,
            BakedLayerPixels {
                image: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [0.3, 0.5, 0.7, 1.0]),
                origin: [0, 0],
            },
        );
    }
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [0.3, 0.5, 0.7, 1.0]),
        layers: layer_bakes,
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let imported = import_psd_bytes(
        &bytes,
        "filters.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let iroot = imported
        .document
        .artwork
        .stacks
        .get(imported.document.composition().result)
        .unwrap();
    assert_eq!(iroot.entries.len(), 2);
    let top_result = imported
        .document
        .artwork
        .occurrences
        .get(iroot.entries[0])
        .unwrap();
    assert_eq!(top_result.name.as_ref(), "GlobalBlur");
    assert!(top_result.visible);
    let hidden_group = imported
        .document
        .artwork
        .occurrences
        .get(iroot.entries[1])
        .unwrap();
    assert!(!hidden_group.visible);
    assert!(matches!(hidden_group.content, OccurrenceContent::Stack(_)));
}

#[test]
fn saved_selections_cap_psb_export_again_diff_and_cancellation() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let doc_color = artwork.compositions.get(artwork.root).unwrap().color;
    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], doc_color, [0.5, 0.5, 0.5, 1.0]),
        )
        .unwrap();
    let paint_h = artwork
        .occurrences
        .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(ph), "Canvas"))
        .unwrap();

    let mut words = vec![0u32; 2 * 8];
    words[0] = 0x00ff_ffff;
    let sel_px = SelectionPixels::bytes([8, 8], [0, 0, 3, 1], words).unwrap();
    let sel = Selection {
        shape: SelectionShape::Pixels(Arc::new(sel_px)),
        affine: Affine::IDENTITY,
        inverted: false,
    };
    let mut entries = vec![paint_h];
    for i in 0..55 {
        let sh = artwork
            .selections
            .insert(
                PortableId::random(),
                SavedSelection {
                    selection: sel.clone(),
                },
            )
            .unwrap();
        let oh = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Selection(sh), format!("Sel {i}")),
            )
            .unwrap();
        entries.push(oh);
    }
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;

    let analysis = analyze_psd_export(&artwork).unwrap();
    assert!(analysis.report.items.iter().any(|i| matches!(
        &i.kind,
        ExportChangeKind::AlphaChannelLimitDropped { dropped: 3, dropped_ids } if dropped_ids.len() == 3
    )));

    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [0.5, 0.5, 0.5, 0.5]),
        layers: BTreeMap::new(),
    };
    let (psb_bytes, report) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions {
            metadata_policy: ExportMetadata {
                    keep: MetadataKeep::None,
                    remove_location: false,
                },
            force_psb: true,
            memory_budget: None,
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(report.use_psb);
    assert_eq!(report.extension(), "psb");
    let parsed_psb = PsdFile::from_bytes(&psb_bytes).unwrap();
    assert_eq!(parsed_psb.header.version, Version::Psb);
    assert_eq!(parsed_psb.header.channels, 4 + 52);

    let imported = import_psd_bytes(
        &psb_bytes,
        "selections.psb",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let imported_art = &imported.document.artwork;
    let imported_root = imported_art.stacks.get(imported_art.compositions.get(imported_art.root).unwrap().result).unwrap();
    let selection_names: Vec<String> = imported_root
        .entries
        .iter()
        .map(|&h| imported_art.occurrences.get(h).unwrap())
        .filter(|o| matches!(o.content, OccurrenceContent::Selection(_)))
        .map(|o| o.name.to_string())
        .collect();
    assert_eq!(selection_names, (0..52).map(|i| format!("Sel {i}")).collect::<Vec<_>>());

    let cancel_err = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(true),
    )
    .unwrap_err();
    assert!(matches!(cancel_err, PsdExportError::Cancelled));

    let layer_a = PortableId::random();
    let layer_b = PortableId::random();
    let prev = ExportReport {
        items: vec![ExportChangeItem {
            kind: ExportChangeKind::VectorAsPixels,
            layer_id: Some(layer_a),
            layer_name: Some("Logo".into()),
        }],
        use_psb: false,
        estimated_bytes: 100,
    };
    let curr = ExportReport {
        items: vec![
            ExportChangeItem {
                kind: ExportChangeKind::VectorAsPixels,
                layer_id: Some(layer_a),
                layer_name: Some("Logo".into()),
            },
            ExportChangeItem {
                kind: ExportChangeKind::VectorAsPixels,
                layer_id: Some(layer_b),
                layer_name: Some("Icon".into()),
            },
        ],
        use_psb: false,
        estimated_bytes: 200,
    };
    let diff = curr.new_losses_since(&prev);
    assert_eq!(diff.len(), 1);
    assert_eq!(diff[0].layer_id, Some(layer_b));

    let _ = PsdBakeKey::Composite;
}

fn single_pixel_paint_source(
    domain: [u32; 2],
    color: DocumentColor,
    pixels: &[([u32; 2], [f32; 4])],
) -> PaintSource {
    let desc = color.paint_descriptor();
    let bpp = desc.bytes_per_pixel().unwrap();
    let tile_sz = TILE_SIZE as usize;
    let mut tile_map: BTreeMap<[u32; 2], Vec<u8>> = BTreeMap::new();
    for &([x, y], rgba) in pixels {
        let coord = [x / TILE_SIZE, y / TILE_SIZE];
        let lx = (x % TILE_SIZE) as usize;
        let ly = (y % TILE_SIZE) as usize;
        let buf = tile_map
            .entry(coord)
            .or_insert_with(|| vec![0u8; tile_sz * tile_sz * bpp]);
        let o = (ly * tile_sz + lx) * bpp;
        match color.depth {
            SampleDepth::U8 => {
                for c in 0..4 {
                    buf[o + c] = (rgba[c].clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            SampleDepth::U16 => {
                for c in 0..4 {
                    let q = (rgba[c].clamp(0.0, 1.0) * 65535.0).round() as u16;
                    buf[o + c * 2..o + c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                }
            }
            SampleDepth::F16 => {
                for c in 0..4 {
                    let bits = f16::from_f32(rgba[c]).to_bits();
                    buf[o + c * 2..o + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                }
            }
            SampleDepth::F32 => {
                for c in 0..4 {
                    buf[o + c * 4..o + c * 4 + 4].copy_from_slice(&rgba[c].to_le_bytes());
                }
            }
        }
    }
    let mut raster = RasterData::default();
    for (coord, buf) in tile_map {
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: coord,
            },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
    }
    PaintSource {
        domain,
        raster: RasterRevision::backed(raster),
        base: None,
        operations: Arc::default(),
    }
}

fn single_pixel_mask_coverage(
    domain: [u32; 2],
    depth: SampleDepth,
    pos: [u32; 2],
    value: f32,
) -> CoverageSource {
    let desc = DocumentColor {
        space: RgbSpace::Srgb,
        depth,
    }
    .coverage_descriptor();
    let tile_sz = TILE_SIZE as usize;
    let bpp = desc.bytes_per_pixel().unwrap();
    let mut buf = vec![0u8; tile_sz * tile_sz * bpp];
    let lx = (pos[0] % TILE_SIZE) as usize;
    let ly = (pos[1] % TILE_SIZE) as usize;
    let o = (ly * tile_sz + lx) * bpp;
    match depth {
        SampleDepth::U8 => {
            buf[o] = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        SampleDepth::U16 => {
            let q = (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
            buf[o..o + 2].copy_from_slice(&q.to_le_bytes());
        }
        SampleDepth::F16 => {
            let bits = f16::from_f32(value).to_bits();
            buf[o..o + 2].copy_from_slice(&bits.to_le_bytes());
        }
        SampleDepth::F32 => {
            buf[o..o + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let mut raster = RasterData::default();
    raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Mask,
            coordinate: [pos[0] / TILE_SIZE, pos[1] / TILE_SIZE],
        },
        RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
    );
    CoverageSource {
        domain,
        default_coverage: 0.0,
        raster: RasterRevision::backed(raster),
        operations: Arc::default(),
    }
}

#[test]
fn b2_moved_groups_and_unlinked_masks_export_in_document_space() {
    let mut artwork = Artwork::new([32, 32]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };

    let p1 = artwork
        .paint
        .insert(
            PortableId::random(),
            single_pixel_paint_source([4, 4], color, &[([0, 0], [1.0, 0.0, 0.0, 1.0])]),
        )
        .unwrap();
    let mut occ1 = Occurrence::new(OccurrenceContent::Paint(p1), "LinkedChild");
    occ1.offset = [1, 1];
    let linked_cov = artwork
        .coverage
        .insert(
            PortableId::random(),
            single_pixel_mask_coverage([4, 4], SampleDepth::U8, [0, 0], 1.0),
        )
        .unwrap();
    occ1.mask = Some(MaskUse {
        source: linked_cov,
        enabled: true,
        linked: true,
        inverted: false,
        offset: [2, 1],
    });
    let h1 = artwork
        .occurrences
        .insert(PortableId::random(), occ1)
        .unwrap();

    let p2 = artwork
        .paint
        .insert(
            PortableId::random(),
            single_pixel_paint_source([4, 4], color, &[([0, 0], [0.0, 1.0, 0.0, 1.0])]),
        )
        .unwrap();
    let mut occ2 = Occurrence::new(OccurrenceContent::Paint(p2), "UnlinkedChild");
    occ2.offset = [3, 4];
    let unlinked_cov = artwork
        .coverage
        .insert(
            PortableId::random(),
            single_pixel_mask_coverage([4, 4], SampleDepth::U8, [0, 0], 1.0),
        )
        .unwrap();
    occ2.mask = Some(MaskUse {
        source: unlinked_cov,
        enabled: true,
        linked: false,
        inverted: false,
        offset: [1, 2],
    });
    let h2 = artwork
        .occurrences
        .insert(PortableId::random(), occ2)
        .unwrap();

    let inner_stack = artwork
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: vec![h2, h1],
            },
        )
        .unwrap();
    let mut inner_occ = Occurrence::new(OccurrenceContent::Stack(inner_stack), "Inner");
    inner_occ.offset = [2, 3];
    let inner_h = artwork
        .occurrences
        .insert(PortableId::random(), inner_occ)
        .unwrap();

    let outer_stack = artwork
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: vec![inner_h],
            },
        )
        .unwrap();
    let mut outer_occ = Occurrence::new(OccurrenceContent::Stack(outer_stack), "Outer");
    outer_occ.offset = [4, 5];
    let outer_h = artwork
        .occurrences
        .insert(PortableId::random(), outer_occ)
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![outer_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([32, 32], RgbSpace::Srgb, SampleDepth::U8, [0.0, 0.0, 0.0, 1.0]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    let linked_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "LinkedChild")
        .unwrap();
    assert_eq!(linked_rec.rect.left, 7);
    assert_eq!(linked_rec.rect.top, 9);
    let psd_format::MaskData::Mask(ref linked_mask) = linked_rec.mask else {
        panic!("expected linked mask");
    };
    assert_eq!(linked_mask.rect.left, 9);
    assert_eq!(linked_mask.rect.top, 10);

    let unlinked_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "UnlinkedChild")
        .unwrap();
    assert_eq!(unlinked_rec.rect.left, 9);
    assert_eq!(unlinked_rec.rect.top, 12);
    let psd_format::MaskData::Mask(ref unlinked_mask) = unlinked_rec.mask else {
        panic!("expected unlinked mask");
    };
    assert_eq!(unlinked_mask.rect.left, 7);
    assert_eq!(unlinked_mask.rect.top, 10);

    let imported = import_psd_bytes(
        &bytes,
        "moved.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let scene = imported.document.scene();
    let find = |name: &str| {
        imported
            .document
            .artwork
            .occurrences
            .iter()
            .find(|(_, _, o)| o.name.as_ref() == name)
            .unwrap()
            .0
    };
    let re1 = find("LinkedChild");
    let re2 = find("UnlinkedChild");
    assert_eq!(scene.layer_origin(Some(re1)), [7, 9]);
    assert_eq!(scene.mask_origin(re1), Some([9, 10]));
    assert_eq!(scene.layer_origin(Some(re2)), [9, 12]);
    assert_eq!(scene.mask_origin(re2), Some([7, 10]));
}

#[test]
fn b5_sparse_large_layers_choose_psb_stream_bands_and_reject_psd_overflow() {
    let mut sparse_art = Artwork::new([30_000, 30_000]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let desc = color.paint_descriptor();
    let tile_sz = TILE_SIZE as usize;
    let mut buf = vec![0u8; tile_sz * tile_sz * 4];
    buf[0..4].copy_from_slice(&[255, 0, 0, 255]);
    let mut entries = Vec::new();
    for i in 0..40 {
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [117, 117],
            },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
        let ph = sparse_art
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: [30_000, 30_000],
                    raster: RasterRevision::backed(raster),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let oh = sparse_art
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(ph), format!("Sparse {i}")),
            )
            .unwrap();
        entries.push(oh);
    }
    let root_stack = sparse_art.compositions.get(sparse_art.root).unwrap().result;
    sparse_art.stacks.get_mut(root_stack).unwrap().entries = entries;

    let analysis = analyze_psd_export(&sparse_art).unwrap();
    assert!(analysis.report.use_psb);
    assert!(analysis.report.estimated_bytes > crate::PSD_MAX_FILE_BYTES);
    assert!(
        analysis
            .report
            .items
            .iter()
            .any(|i| i.kind == ExportChangeKind::LargeDocumentPsb)
    );

    let mut band_art = Artwork::new([4096, 4096]).unwrap();
    let band_ph = band_art
        .paint
        .insert(
            PortableId::random(),
            single_pixel_paint_source(
                [4096, 4096],
                color,
                &[
                    ([0, 0], [1.0, 0.0, 0.0, 1.0]),
                    ([4095, 4095], [0.0, 0.0, 1.0, 1.0]),
                ],
            ),
        )
        .unwrap();
    let band_oh = band_art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(band_ph), "SparseBand"),
        )
        .unwrap();
    let band_root = band_art.compositions.get(band_art.root).unwrap().result;
    band_art.stacks.get_mut(band_root).unwrap().entries = vec![band_oh];

    let band_analysis = analyze_psd_export(&band_art).unwrap();
    let mut band_bakes = PsdBakedAssets {
        composite: solid_source_image(
            [4096, 4096],
            RgbSpace::Srgb,
            SampleDepth::U8,
            [0.0, 0.0, 0.0, 1.0],
        ),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &band_art,
        &band_analysis,
        &mut band_bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let imported = import_psd_bytes(
        &bytes,
        "band.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let re_occ = imported
        .document
        .artwork
        .occurrences
        .iter()
        .find(|(_, _, o)| o.name.as_ref() == "SparseBand")
        .unwrap()
        .2;
    let OccurrenceContent::Paint(re_ph) = re_occ.content else {
        panic!("expected paint");
    };
    let re_paint = imported.document.artwork.paint.get(re_ph).unwrap();
    assert_eq!(re_paint.domain, [4096, 4096]);
    let data = re_paint.raster.try_data().unwrap().unwrap();
    let tl_tile = data
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap();
    let tl = tl_tile
        .wait_backing_cancellable(&AtomicBool::new(false))
        .unwrap()
        .decode_on_worker()
        .unwrap();
    assert_eq!(&tl[0..4], &[255, 0, 0, 255]);
    let br_tile = data
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [15, 15],
        })
        .unwrap();
    let br = br_tile
        .wait_backing_cancellable(&AtomicBool::new(false))
        .unwrap()
        .decode_on_worker()
        .unwrap();
    let br_off = (255 * 256 + 255) * 4;
    assert_eq!(&br[br_off..br_off + 4], &[0, 0, 255, 255]);

    assert!(matches!(
        crate::export::check_psd_limits(Version::Psd, [30_001, 4096], 0),
        Err(PsdExportError::ExceedsPsdLimit)
    ));
    assert!(matches!(
        crate::export::check_psd_limits(Version::Psd, [4096, 4096], PSD_MAX_FILE_BYTES + 1),
        Err(PsdExportError::ExceedsPsdLimit)
    ));
    assert!(crate::export::check_psd_limits(Version::Psb, [30_001, 4096], PSD_MAX_FILE_BYTES + 1).is_ok());
}

#[test]
fn b6_empty_selection_named_transparency_does_not_become_merged_alpha() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U16,
    };
    artwork.compositions.get_mut(artwork.root).unwrap().color = color;

    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], color, [0.4, 0.6, 0.8, 1.0]),
        )
        .unwrap();
    let paint_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "Opaque"),
        )
        .unwrap();

    let sel_h = artwork
        .selections
        .insert(
            PortableId::random(),
            SavedSelection {
                selection: Selection::empty(),
            },
        )
        .unwrap();
    let sel_occ_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Selection(sel_h), "Transparency"),
        )
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![paint_h, sel_occ_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U16, [0.4, 0.6, 0.8, 1.0]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.header.channels, 5);
    assert!(parsed.merged_has_alpha());
    assert!(parsed.global_blocks.iter().any(|b| b.key == *b"Mt16"));

    let imported = import_psd_bytes(
        &bytes,
        "trans_sel.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let saved_comp = imported.saved_composite.as_ref().unwrap();
    let tile = saved_comp
        .image
        .tiles
        .get(&[0, 0])
        .unwrap()
        .decode_on_worker()
        .unwrap();
    let alpha = u16::from_le_bytes([tile[6], tile[7]]);
    assert_eq!(alpha, u16::MAX);

    let sel_names: Vec<String> = imported
        .document
        .artwork
        .occurrences
        .iter()
        .filter(|(_, _, o)| matches!(o.content, OccurrenceContent::Selection(_)))
        .map(|(_, _, o)| o.name.to_string())
        .collect();
    assert_eq!(sel_names, vec!["Transparency"]);
}

#[test]
fn sf7_hidden_unattached_filter_keeps_originals_visible() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], color, [1.0, 0.0, 0.0, 0.5]),
        )
        .unwrap();
    let paint_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "SemiRed"),
        )
        .unwrap();

    let mut blur = new_fx("gaussian_blur");
    blur.set("sigma", EffectValue::Number(2.0)).unwrap();
    let eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(blur.program, blur.values, [8, 8]),
        )
        .unwrap();
    let mut blur_occ = Occurrence::new(OccurrenceContent::Effect(eh), "HiddenBlur");
    blur_occ.visible = false;
    let blur_h = artwork
        .occurrences
        .insert(PortableId::random(), blur_occ)
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![blur_h, paint_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut layers = BTreeMap::new();
    for req in &analysis.bakes {
        layers.insert(
            req.key,
            BakedLayerPixels {
                image: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [1.0, 0.0, 0.0, 0.5]),
                origin: [0, 0],
            },
        );
    }
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [1.0, 0.0, 0.0, 0.5]),
        layers,
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    let blur_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "HiddenBlur")
        .unwrap();
    assert_ne!(blur_rec.flags.0 & 0x02, 0);

    let orig_group = parsed
        .layers()
        .iter()
        .find(|r| r.name().starts_with("HiddenBlur (original layers"))
        .unwrap();
    assert_eq!(orig_group.flags.0 & 0x02, 0);
}

#[test]
fn sf8_extent_exceeding_max_extent_is_rejected() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let mut paint = solid_paint_source([8, 8], color, [1.0, 1.0, 1.0, 1.0]);
    paint.domain = [layer_core::MAX_EXTENT + 1, 8];
    paint.base = Some(layer_core::authored::PaintBase::new(
        solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [1.0, 1.0, 1.0, 1.0]).into(),
    ));
    let ph = artwork.paint.insert(PortableId::random(), paint).unwrap();
    let oh = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "TooWide"),
        )
        .unwrap();
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![oh];

    assert!(matches!(
        analyze_psd_export(&artwork),
        Err(PsdExportError::InvalidArtwork(_))
    ));
}

#[test]
fn sf9_adjustment_fidelity_and_gradient_scale_geometry() {
    let check_baked = |depth: SampleDepth, fx: EffectInstance, name: &str| {
        let mut artwork = Artwork::new([16, 16]).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().color = DocumentColor {
            space: RgbSpace::Srgb,
            depth,
        };
        let ph = artwork
            .paint
            .insert(
                PortableId::random(),
                solid_paint_source(
                    [16, 16],
                    DocumentColor {
                        space: RgbSpace::Srgb,
                        depth,
                    },
                    [0.5, 0.5, 0.5, 1.0],
                ),
            )
            .unwrap();
        let paint_h = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(ph), "Base"),
            )
            .unwrap();
        let eh = artwork
            .effects
            .insert(
                PortableId::random(),
                EffectApplication::new(fx.program, fx.values, [16, 16]),
            )
            .unwrap();
        let fx_h = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Effect(eh), name),
            )
            .unwrap();
        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![fx_h, paint_h];
        analyze_psd_export(&artwork).unwrap()
    };

    let mut unclamped_float_levels = new_fx("levels");
    unclamped_float_levels
        .set("clamp_input", EffectValue::Toggle(false))
        .unwrap();
    let a = check_baked(SampleDepth::F32, unclamped_float_levels, "FloatLevels");
    assert!(a.report.items.iter().any(|i| matches!(
        &i.kind,
        ExportChangeKind::FilterMergedWithBelow { effect_id, .. } if effect_id == "levels"
    )));

    let mut unclamped_u8_levels = new_fx("levels");
    unclamped_u8_levels
        .set("clamp_input", EffectValue::Toggle(false))
        .unwrap();
    unclamped_u8_levels
        .set("black", EffectValue::Number(0.2))
        .unwrap();
    unclamped_u8_levels
        .set("output_black", EffectValue::Number(0.2))
        .unwrap();
    let b = check_baked(SampleDepth::U8, unclamped_u8_levels, "U8UnclampedLevels");
    assert!(b.report.items.iter().any(|i| matches!(
        &i.kind,
        ExportChangeKind::FilterMergedWithBelow { effect_id, .. } if effect_id == "levels"
    )));

    let mut vib_no_skin = new_fx("vibrance");
    vib_no_skin
        .set("vibrance", EffectValue::Number(50.0))
        .unwrap();
    vib_no_skin
        .set("protect_skin", EffectValue::Toggle(false))
        .unwrap();
    let c = check_baked(SampleDepth::U8, vib_no_skin, "VibNoSkin");
    assert!(c.report.items.iter().any(|i| matches!(
        &i.kind,
        ExportChangeKind::FilterMergedWithBelow { effect_id, .. } if effect_id == "vibrance"
    )));

    let mut artwork = Artwork::new([100, 50]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let mut pf = new_fx("photo_filter");
    pf.set(
        "color",
        EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [1.0, 0.5, 0.0, 0.5]).unwrap()),
    )
    .unwrap();
    pf.set("density", EffectValue::Number(80.0)).unwrap();
    let pf_eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(pf.program, pf.values, [100, 50]),
        )
        .unwrap();
    let pf_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(pf_eh), "PFAlpha"),
        )
        .unwrap();

    let mut gf = new_fx("gradient_fill");
    gf.set_choice("style", "reflected").unwrap();
    gf.set("angle", EffectValue::Number(0.0)).unwrap();
    gf.set("scale", EffectValue::Number(100.0)).unwrap();
    gf.set(
        "gradient",
        EffectValue::Gradient(GradientDefinition::new(vec![
            GradientStop {
                position: 0.0,
                color: RgbColor::new(RgbSpace::Srgb, [0.0, 0.0, 0.0, 1.0]).unwrap(),
            },
            GradientStop {
                position: 1.0,
                color: RgbColor::new(RgbSpace::Srgb, [1.0, 1.0, 1.0, 1.0]).unwrap(),
            },
        ])),
    )
    .unwrap();
    let gf_eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(gf.program, gf.values, [100, 50]),
        )
        .unwrap();
    let gf_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(gf_eh), "ReflectedGrad"),
        )
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![pf_h, gf_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut layers = BTreeMap::new();
    for req in &analysis.bakes {
        layers.insert(
            req.key,
            BakedLayerPixels {
                image: solid_source_image(
                    [100, 50],
                    color.space,
                    color.depth,
                    [0.5, 0.5, 0.5, 1.0],
                ),
                origin: [0, 0],
            },
        );
    }
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([100, 50], color.space, color.depth, [0.5, 0.5, 0.5, 1.0]),
        layers,
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    let gf_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "ReflectedGrad")
        .unwrap();
    let gdfl_block = gf_rec.blocks.iter().find(|b| b.key == *b"GdFl").unwrap();
    let desc = psd_format::descriptor::VersionedDescriptor::from_bytes(&gdfl_block.data)
        .unwrap()
        .descriptor;
    let scl = match desc.get("Scl ") {
        Some(psd_format::descriptor::Value::UnitFloat { value, .. }) => *value,
        other => panic!("expected Scl UnitFloat, got {other:?}"),
    };
    assert!((scl - 200.0).abs() < 1e-3, "expected 200%, got {scl}");
    assert_eq!(
        desc.get("Algn"),
        Some(&psd_format::descriptor::Value::Boolean(true))
    );

    let imported = import_psd_bytes(
        &bytes,
        "sf9.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let re_pf = imported
        .document
        .artwork
        .occurrences
        .iter()
        .find(|(_, _, o)| o.name.as_ref() == "PFAlpha")
        .unwrap()
        .2;
    let OccurrenceContent::Effect(re_pf_eh) = re_pf.content else {
        panic!("expected effect");
    };
    let re_pf_app = imported.document.artwork.effects.get(re_pf_eh).unwrap();
    let pf_view = layer_core::EffectView::new(&re_pf_app.program, &re_pf_app.values);
    let density = match pf_view.value("density") {
        Some(EffectValue::Number(v)) => *v,
        other => panic!("expected density, got {other:?}"),
    };
    assert!((density - 40.0).abs() < 1.5, "expected ~40.0, got {density}");

    let re_gf = imported
        .document
        .artwork
        .occurrences
        .iter()
        .find(|(_, _, o)| o.name.as_ref() == "ReflectedGrad")
        .unwrap()
        .2;
    let OccurrenceContent::Effect(re_gf_eh) = re_gf.content else {
        panic!("expected effect");
    };
    let re_gf_app = imported.document.artwork.effects.get(re_gf_eh).unwrap();
    let gf_view = layer_core::EffectView::new(&re_gf_app.program, &re_gf_app.values);
    let scale = match gf_view.value("scale") {
        Some(EffectValue::Number(v)) => *v,
        other => panic!("expected scale, got {other:?}"),
    };
    assert!((scale - 100.0).abs() < 0.5, "expected ~100, got {scale}");
}

#[test]
fn sf11_attached_effects_list_every_effect_reordered_selections_and_collapsed_group_selections() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], color, [0.5, 0.5, 0.5, 1.0]),
        )
        .unwrap();
    let paint_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "Owner"),
        )
        .unwrap();

    let mut blur = new_fx("gaussian_blur");
    blur.set("sigma", EffectValue::Number(2.0)).unwrap();
    let blur_eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(blur.program, blur.values, [8, 8]),
        )
        .unwrap();
    let mut blur_occ = Occurrence::new(OccurrenceContent::Effect(blur_eh), "Blur");
    blur_occ.attachment = Attachment::Effect;
    let blur_h = artwork
        .occurrences
        .insert(PortableId::random(), blur_occ)
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![blur_h, paint_h];
    let first = analyze_psd_export(&artwork).unwrap();

    let curves = new_fx("curves");
    let curves_eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(curves.program, curves.values, [8, 8]),
        )
        .unwrap();
    let mut curves_occ = Occurrence::new(OccurrenceContent::Effect(curves_eh), "CurvesFx");
    curves_occ.attachment = Attachment::Effect;
    let curves_id = PortableId::random();
    let curves_h = artwork.occurrences.insert(curves_id, curves_occ).unwrap();
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![curves_h, blur_h, paint_h];
    let second = analyze_psd_export(&artwork).unwrap();
    let diff = second.report.new_losses_since(&first.report);
    assert!(diff.iter().any(|i| i.layer_id == Some(curves_id)));

    let mut sel_art = Artwork::new([8, 8]).unwrap();
    let sel_entries: Vec<_> = (0..53)
        .map(|i| {
            let sh = sel_art
                .selections
                .insert(
                    PortableId::random(),
                    SavedSelection {
                        selection: Selection::empty(),
                    },
                )
                .unwrap();
            sel_art
                .occurrences
                .insert(
                    PortableId::random(),
                    Occurrence::new(OccurrenceContent::Selection(sh), format!("S{i}")),
                )
                .unwrap()
        })
        .collect();
    let sel_root = sel_art.compositions.get(sel_art.root).unwrap().result;
    sel_art.stacks.get_mut(sel_root).unwrap().entries = sel_entries.clone();
    let before = analyze_psd_export(&sel_art).unwrap();
    let mut reordered = sel_entries;
    reordered.swap(0, 52);
    sel_art.stacks.get_mut(sel_root).unwrap().entries = reordered;
    let after = analyze_psd_export(&sel_art).unwrap();
    assert!(!after.report.new_losses_since(&before.report).is_empty());

    let mut grp_art = Artwork::new([8, 8]).unwrap();
    let gp = grp_art
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], color, [1.0, 0.0, 0.0, 1.0]),
        )
        .unwrap();
    let gp_h = grp_art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(gp), "InGroup"),
        )
        .unwrap();
    let gs = grp_art
        .selections
        .insert(
            PortableId::random(),
            SavedSelection {
                selection: Selection::empty(),
            },
        )
        .unwrap();
    let gs_h = grp_art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Selection(gs), "NestedSel"),
        )
        .unwrap();
    let g_stack = grp_art
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: vec![gp_h, gs_h],
            },
        )
        .unwrap();
    let g_h = grp_art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Stack(g_stack), "CollapsedGroup"),
        )
        .unwrap();
    let mut gblur = new_fx("gaussian_blur");
    gblur.set("sigma", EffectValue::Number(2.0)).unwrap();
    let gblur_eh = grp_art
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(gblur.program, gblur.values, [8, 8]),
        )
        .unwrap();
    let mut gblur_occ = Occurrence::new(OccurrenceContent::Effect(gblur_eh), "GBlur");
    gblur_occ.attachment = Attachment::Effect;
    let gblur_h = grp_art
        .occurrences
        .insert(PortableId::random(), gblur_occ)
        .unwrap();
    let grp_root = grp_art.compositions.get(grp_art.root).unwrap().result;
    grp_art.stacks.get_mut(grp_root).unwrap().entries = vec![gblur_h, g_h];

    let grp_analysis = analyze_psd_export(&grp_art).unwrap();
    assert_eq!(grp_analysis.selections, vec![gs_h]);
}

#[test]
fn sf12_float_solid_fill_linear_merged_alpha_and_16bit_mask_precision() {
    let mut f32_art = Artwork::new([4, 4]).unwrap();
    let f32_color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    };
    {
        let comp = f32_art.compositions.get_mut(f32_art.root).unwrap();
        comp.color = f32_color;
        comp.blend = BlendSpace::Linear;
    }
    let mut solid = new_fx("solid_color");
    solid
        .set(
            "color",
            EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [0.5, 0.5, 0.5, 1.0]).unwrap()),
        )
        .unwrap();
    let solid_eh = f32_art
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(solid.program, solid.values, [4, 4]),
        )
        .unwrap();
    let solid_h = f32_art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(solid_eh), "MidGrayFill"),
        )
        .unwrap();
    let f32_root = f32_art.compositions.get(f32_art.root).unwrap().result;
    f32_art.stacks.get_mut(f32_root).unwrap().entries = vec![solid_h];

    let f32_analysis = analyze_psd_export(&f32_art).unwrap();
    let mut f32_bakes = PsdBakedAssets {
        composite: solid_source_image(
            [4, 4],
            RgbSpace::Srgb,
            SampleDepth::F32,
            [0.214, 0.214, 0.214, 0.999_999_5],
        ),
        layers: BTreeMap::new(),
    };
    let (f32_bytes, _) = export_psd_bytes(
        &f32_art,
        &f32_analysis,
        &mut f32_bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let parsed_f32 = PsdFile::from_bytes(&f32_bytes).unwrap();
    assert_eq!(parsed_f32.header.channels, 4);
    assert!(parsed_f32.merged_has_alpha());
    let fill_rec = &parsed_f32.layers()[0];
    let decoded_r = fill_rec.decode_channel(0, 32, Version::Psd).unwrap();
    let r_sample = f32::from_be_bytes([decoded_r[0], decoded_r[1], decoded_r[2], decoded_r[3]]);
    let expected_linear = RgbSpace::Srgb.decode(0.5) as f32;
    assert!(
        (r_sample - expected_linear).abs() < 1e-3,
        "expected linear ~{expected_linear}, got {r_sample}"
    );

    let mut u16_art = Artwork::new([8, 8]).unwrap();
    let u16_color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U16,
    };
    u16_art.compositions.get_mut(u16_art.root).unwrap().color = u16_color;
    let ph = u16_art
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], u16_color, [1.0, 1.0, 1.0, 1.0]),
        )
        .unwrap();
    let mut occ = Occurrence::new(OccurrenceContent::Paint(ph), "SubtleMask");
    let cov_h = u16_art
        .coverage
        .insert(
            PortableId::random(),
            single_pixel_mask_coverage([8, 8], SampleDepth::U16, [3, 4], 1.0 / 65535.0),
        )
        .unwrap();
    occ.mask = Some(MaskUse {
        source: cov_h,
        enabled: true,
        linked: true,
        inverted: false,
        offset: [0, 0],
    });
    let oh = u16_art
        .occurrences
        .insert(PortableId::random(), occ)
        .unwrap();
    let u16_root = u16_art.compositions.get(u16_art.root).unwrap().result;
    u16_art.stacks.get_mut(u16_root).unwrap().entries = vec![oh];

    let u16_analysis = analyze_psd_export(&u16_art).unwrap();
    let mut u16_bakes = PsdBakedAssets {
        composite: solid_source_image(
            [8, 8],
            RgbSpace::Srgb,
            SampleDepth::U16,
            [1.0, 1.0, 1.0, 1.0],
        ),
        layers: BTreeMap::new(),
    };
    let (u16_bytes, _) = export_psd_bytes(
        &u16_art,
        &u16_analysis,
        &mut u16_bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let parsed_u16 = PsdFile::from_bytes(&u16_bytes).unwrap();
    let mask_rec = &parsed_u16.layers()[0];
    let psd_format::MaskData::Mask(ref mask) = mask_rec.mask else {
        panic!("expected mask");
    };
    assert_eq!(mask.rect.left, 3);
    assert_eq!(mask.rect.top, 4);
    assert_eq!(mask.rect.right, 4);
    assert_eq!(mask.rect.bottom, 5);
    let decoded_mask = mask_rec.decode_channel(-2, 16, Version::Psd).unwrap();
    assert_eq!(u16::from_be_bytes([decoded_mask[0], decoded_mask[1]]), 1);
}

#[test]
fn sf13_reports_inverted_mask_diagonal_guides_and_layer_color_modes() {
    let mut artwork = Artwork::new([16, 16]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };

    let guides = Guides {
        rulers: vec![
            Ruler::new(
                PortableId::random(),
                RulerGeometry::Straight {
                    start: Point { x: 4.0, y: 0.0 },
                    end: Point { x: 4.0, y: 16.0 },
                    parallel: false,
                },
            ),
            Ruler::new(
                PortableId::random(),
                RulerGeometry::Straight {
                    start: Point { x: 0.0, y: 0.0 },
                    end: Point { x: 16.0, y: 16.0 },
                    parallel: false,
                },
            ),
        ],
    };
    artwork
        .guides
        .insert(PortableId::random(), guides)
        .unwrap();

    let descriptor = color.paint_descriptor();
    let mut gray_raster = RasterData::default();
    gray_raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        },
        RasterTile::backed(
            TileBlob::encode(
                descriptor,
                &vec![0u8; descriptor.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()],
            )
            .unwrap(),
        ),
    );
    let gray_ph = artwork
        .paint
        .insert(
            PortableId::random(),
            PaintSource {
                domain: [16, 16],
                raster: RasterRevision::backed(gray_raster),
                base: None,
                operations: Arc::default(),
            },
        )
        .unwrap();
    let mut gray_occ = Occurrence::new(OccurrenceContent::Paint(gray_ph), "GrayLayer");
    gray_occ.color_reduction = Some(ColorReduction::Grayscale);
    let cov_h = artwork
        .coverage
        .insert(
            PortableId::random(),
            single_pixel_mask_coverage([16, 16], SampleDepth::U8, [1, 1], 1.0),
        )
        .unwrap();
    gray_occ.mask = Some(MaskUse {
        source: cov_h,
        enabled: true,
        linked: true,
        inverted: true,
        offset: [0, 0],
    });
    let gray_h = artwork
        .occurrences
        .insert(PortableId::random(), gray_occ)
        .unwrap();

    let mut tt_raster = RasterData::default();
    tt_raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        },
        RasterTile::backed(
            TileBlob::encode(descriptor, &vec![0u8; descriptor.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()]).unwrap(),
        ),
    );
    let tt_ph = artwork
        .paint
        .insert(
            PortableId::random(),
            PaintSource {
                domain: [16, 16],
                raster: RasterRevision::backed(tt_raster),
                base: None,
                operations: Arc::default(),
            },
        )
        .unwrap();
    let mut tt_occ = Occurrence::new(OccurrenceContent::Paint(tt_ph), "TwoToneLayer");
    tt_occ.color_reduction = Some(ColorReduction::TwoTone(Default::default()));
    let tt_h = artwork.occurrences.insert(PortableId::random(), tt_occ).unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![tt_h, gray_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    assert!(analysis.report.items.iter().any(|i| {
        i.kind == ExportChangeKind::NonOrthogonalGuidesDropped { dropped: 1 }
    }));
    let mut parallel_art = Artwork::new([16, 16]).unwrap();
    parallel_art
        .guides
        .insert(
            PortableId::random(),
            Guides {
                rulers: vec![
                    Ruler::new(
                        PortableId::random(),
                        RulerGeometry::Straight {
                            start: Point { x: 4.0, y: 0.0 },
                            end: Point { x: 4.0, y: 16.0 },
                            parallel: false,
                        },
                    ),
                    Ruler::new(
                        PortableId::random(),
                        RulerGeometry::Straight {
                            start: Point { x: 8.0, y: 0.0 },
                            end: Point { x: 8.0, y: 16.0 },
                            parallel: true,
                        },
                    ),
                ],
            },
        )
        .unwrap();
    let parallel_analysis = analyze_psd_export(&parallel_art).unwrap();
    assert!(parallel_analysis.report.items.iter().any(|i| {
        i.kind == ExportChangeKind::NonOrthogonalGuidesDropped { dropped: 1 }
    }));
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([16, 16], RgbSpace::Srgb, SampleDepth::U8, [0.0, 0.0, 0.0, 1.0]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &parallel_art,
        &parallel_analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let imported = import_psd_bytes(
        &bytes,
        "parallel.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let imported_guides: Vec<_> = imported.document.rulers().collect();
    assert_eq!(imported_guides.len(), 1);
    assert!(!imported_guides[0].geometry.is_parallel());
    assert!(analysis.report.items.iter().any(|i| {
        i.kind == ExportChangeKind::MaskInversionBaked
            && i.layer_name.as_deref() == Some("GrayLayer")
    }));
    let mode_layers: Vec<&str> = analysis
        .report
        .items
        .iter()
        .filter(|i| i.kind == ExportChangeKind::LayerColorModeToRgb)
        .filter_map(|i| i.layer_name.as_deref())
        .collect();
    assert!(mode_layers.contains(&"GrayLayer"));
    assert!(mode_layers.contains(&"TwoToneLayer"));
    assert_eq!([gray_h, tt_h].map(|h| analysis.bakes.iter().any(|bake| bake.key == PsdBakeKey::Layer(h))), [true; 2]);
}

#[test]
fn perspective_guides_are_left_out_of_psd_and_reported() {
    let mut artwork = Artwork::new([16, 16]).unwrap();
    let guide = layer_core::Perspective::preset(layer_core::PerspectivePreset::TwoPoint, Point { x: 16., y: 16. }, None);
    artwork.guides.insert(PortableId::random(), Guides {
        rulers: vec![Ruler::new(PortableId::random(), RulerGeometry::Perspective(guide))],
    }).unwrap();
    let analysis = analyze_psd_export(&artwork).unwrap();
    assert!(analysis.report.items.iter().any(|i| i.kind == ExportChangeKind::PerspectiveGuidesDropped { dropped: 1 }));
    assert!(!analysis.report.items.iter().any(|i| matches!(i.kind, ExportChangeKind::NonOrthogonalGuidesDropped { .. } | ExportChangeKind::SymmetryGuidesDropped { .. })));
}

#[test]
fn m15_cancellation_aborts_streaming_encode_and_writer() {
    struct CancelAfterFirstWrite<'a> {
        inner: std::io::Cursor<Vec<u8>>,
        cancelled: &'a AtomicBool,
        writes: usize,
    }
    impl std::io::Write for CancelAfterFirstWrite<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            let n = self.inner.write(buf)?;
            if self.writes >= 2 {
                self.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    impl std::io::Seek for CancelAfterFirstWrite<'_> {
        fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    let mut artwork = Artwork::new([256, 256]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U16,
    };
    artwork.compositions.get_mut(artwork.root).unwrap().color = color;
    let desc = color.paint_descriptor();
    let mut noisy = vec![0u8; desc.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()];
    let mut state = 0x1234_5678_9abc_def0u64;
    for byte in &mut noisy {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *byte = (state >> 56) as u8;
    }
    let mut raster = RasterData::default();
    raster.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        },
        RasterTile::backed(TileBlob::encode(desc, &noisy).unwrap()),
    );
    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            PaintSource {
                domain: [256, 256],
                raster: RasterRevision::backed(raster),
                base: None,
                operations: Arc::default(),
            },
        )
        .unwrap();
    let oh = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "Noisy"),
        )
        .unwrap();
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![oh];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image(
            [256, 256],
            RgbSpace::Srgb,
            SampleDepth::U16,
            [0.3, 0.6, 0.9, 1.0],
        ),
        layers: BTreeMap::new(),
    };
    let cancelled = AtomicBool::new(false);
    let mut sink = CancelAfterFirstWrite {
        inner: std::io::Cursor::new(Vec::new()),
        cancelled: &cancelled,
        writes: 0,
    };
    let err = crate::export_psd_to_writer(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &cancelled,
        &mut sink,
    )
    .unwrap_err();
    assert!(matches!(err, PsdExportError::Cancelled));
}

#[test]
fn ir1_and_ir2_group_blend_mode_in_record_and_curves_crv_extra_block() {
    let mut artwork = Artwork::new([8, 8]).unwrap();
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let ph = artwork
        .paint
        .insert(
            PortableId::random(),
            solid_paint_source([8, 8], color, [0.5, 0.5, 0.5, 1.0]),
        )
        .unwrap();
    let paint_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(ph), "Leaf"),
        )
        .unwrap();

    let mul_stack = artwork
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: vec![paint_h],
            },
        )
        .unwrap();
    let mut mul_occ = Occurrence::new(OccurrenceContent::Stack(mul_stack), "MulGroup");
    mul_occ.blend = LayerBlend::Multiply;
    let mul_h = artwork
        .occurrences
        .insert(PortableId::random(), mul_occ)
        .unwrap();

    let pass_stack = artwork
        .stacks
        .insert(
            PortableId::random(),
            Stack {
                entries: vec![mul_h],
            },
        )
        .unwrap();
    let mut pass_occ = Occurrence::new(OccurrenceContent::Stack(pass_stack), "PassGroup");
    pass_occ.blend = LayerBlend::PassThrough;
    let pass_h = artwork
        .occurrences
        .insert(PortableId::random(), pass_occ)
        .unwrap();

    let mut curves = new_fx("curves");
    curves
        .set(
            "rgb",
            EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]]),
        )
        .unwrap();
    let curves_eh = artwork
        .effects
        .insert(
            PortableId::random(),
            EffectApplication::new(curves.program, curves.values, [8, 8]),
        )
        .unwrap();
    let curves_h = artwork
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Effect(curves_eh), "CurvesAdj"),
        )
        .unwrap();

    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![curves_h, pass_h];

    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([8, 8], RgbSpace::Srgb, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(
        &artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    let pass_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "PassGroup")
        .unwrap();
    assert_eq!(pass_rec.blend_mode, psd_format::BlendMode::PassThrough);
    assert_eq!(
        pass_rec.section_divider().unwrap().blend_mode,
        Some(psd_format::BlendMode::PassThrough)
    );

    let mul_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "MulGroup")
        .unwrap();
    assert_eq!(mul_rec.blend_mode, psd_format::BlendMode::Multiply);
    assert_eq!(
        mul_rec.section_divider().unwrap().blend_mode,
        Some(psd_format::BlendMode::Multiply)
    );

    let curv_rec = parsed
        .layers()
        .iter()
        .find(|r| r.name() == "CurvesAdj")
        .unwrap();
    let curv_block = curv_rec.blocks.iter().find(|b| b.key == *b"curv").unwrap();
    let marker_pos = curv_block
        .data
        .windows(4)
        .position(|w| w == b"Crv ")
        .expect("curv block must contain Crv  extra block");
    let extra = &curv_block.data[marker_pos + 4..];
    assert_eq!(u16::from_be_bytes([extra[0], extra[1]]), 4);
    assert_eq!(
        u32::from_be_bytes([extra[2], extra[3], extra[4], extra[5]]),
        4
    );

    let reencoded = parsed.to_bytes().unwrap();
    let imported = import_psd_bytes(
        &reencoded,
        "curves_groups.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        imported
            .document
            .artwork
            .occurrences
            .iter()
            .any(|(_, _, o)| o.name.as_ref() == "CurvesAdj")
    );
}

#[test]
fn exported_gradients_reimport_and_export_again_unchanged() {
    let space = RgbSpace::Srgb;
    let gradient = |stops: &[(f32, [f32; 4])]| {
        let mut ramp = GradientDefinition::new(
            stops
                .iter()
                .map(|&(position, rgba)| GradientStop { position, color: RgbColor::new(space, rgba).unwrap() })
                .collect(),
        );
        ramp.interpolation = ColorMixSpace::Classic;
        ramp
    };
    let fill_ramp = gradient(&[
        (0.0, [0.1, 0.2, 0.9, 1.0]),
        (0.375, [0.9, 0.3, 0.1, 0.6]),
        (1.0, [1.0, 0.9, 0.4, 1.0]),
    ]);
    let map_ramp = gradient(
        &(0..12)
            .map(|i| {
                let t = if i == 11 { 1.0 } else { i as f32 / 16.0 };
                (t, [t, (i % 2) as f32, 1.0 - t, if i % 3 == 1 { 147.0 / 255.0 } else { 1.0 }])
            })
            .collect::<Vec<_>>(),
    );
    let mut fill = new_fx("gradient_fill");
    fill.set_choice("style", "linear").unwrap();
    fill.set("angle", EffectValue::Number(90.0)).unwrap();
    fill.set("gradient", EffectValue::Gradient(fill_ramp.clone())).unwrap();
    let mut map = new_fx("gradient_map");
    map.set("gradient", EffectValue::Gradient(map_ramp.clone())).unwrap();

    let mut artwork = Artwork::new([8, 8]).unwrap();
    let mut entries = Vec::new();
    for (name, inst) in [("Map", map), ("Fill", fill)] {
        let app = EffectApplication::new(inst.program, inst.values, [8, 8]);
        let eh = artwork.effects.insert(PortableId::random(), app).unwrap();
        let oh = artwork
            .occurrences
            .insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(eh), name))
            .unwrap();
        entries.push(oh);
    }
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;

    let export = |artwork: &Artwork| {
        let analysis = analyze_psd_export(artwork).unwrap();
        let layers = analysis
            .bakes
            .iter()
            .map(|req| {
                let image = solid_source_image([8, 8], space, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]);
                (req.key, BakedLayerPixels { image, origin: [0, 0] })
            })
            .collect();
        let mut bakes = PsdBakedAssets {
            composite: solid_source_image([8, 8], space, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]),
            layers,
        };
        export_psd_bytes(artwork, &analysis, &mut bakes, &PsdExportOptions::default(), &AtomicBool::new(false))
            .unwrap()
            .0
    };
    let saved_gradients = |bytes: &[u8]| {
        let parsed = PsdFile::from_bytes(bytes).unwrap();
        let block = |name: &str, key: &[u8; 4]| {
            let rec = parsed.layers().iter().find(|r| r.name() == name).unwrap();
            rec.block(key).unwrap().data.clone()
        };
        let fill = psd_format::descriptor::VersionedDescriptor::from_bytes(&block("Fill", b"GdFl"))
            .unwrap()
            .descriptor;
        (block("Map", b"grdm"), fill.get_object("Grad").unwrap().clone())
    };
    let first = export(&artwork);
    let (first_map, grad) = saved_gradients(&first);
    let list = |key: &str| match grad.get(key) {
        Some(psd_format::descriptor::Value::List(items)) => items
            .iter()
            .map(|item| match item {
                psd_format::descriptor::Value::Descriptor(stop) => stop.clone(),
                other => panic!("{key} holds {other:?}"),
            })
            .collect::<Vec<_>>(),
        other => panic!("{key} is {other:?}"),
    };
    let (colors, opacities) = (list("Clrs"), list("Trns"));
    let locations: Vec<f64> = colors.iter().map(|stop| stop.get_number("Lctn").unwrap()).collect();
    assert_eq!(locations, [0, 1, 64, 1472, 1535, 1536, 1537, 1600, 4032, 4095, 4096].map(f64::from));
    for (color, opacity) in colors.iter().zip(&opacities) {
        let at = color.get_number("Lctn").unwrap();
        let rgb = color.get_object("Clr ").unwrap();
        let written = ["Rd  ", "Grn ", "Bl  "]
            .map(|key| rgb.get_number(key).unwrap() / 255.0)
            .into_iter()
            .chain([opacity.get_number("Opct").unwrap() / 100.0]);
        let capy = fill_ramp.sample((at / 4096.0) as f32, space).unwrap().rgba;
        assert!(
            written.clone().zip(capy).all(|(w, c)| (w - f64::from(c)).abs() <= 1e-5),
            "location {at}: wrote {:?}, Capy draws {capy:?}",
            written.collect::<Vec<_>>()
        );
    }

    let imported =
        import_psd_bytes(&first, "gradients.psd", &PsdImportLimits::default(), &AtomicBool::new(false))
            .unwrap();
    let artwork = &imported.document.artwork;
    let root = artwork.stacks.get(imported.document.composition().result).unwrap();
    for (&handle, original) in root.entries.iter().zip([&map_ramp, &fill_ramp]) {
        let occurrence = artwork.occurrences.get(handle).unwrap();
        let OccurrenceContent::Effect(eh) = occurrence.content else {
            panic!("{} did not import live: {:?}", occurrence.name, imported.report.items);
        };
        let effect = artwork.effects.get(eh).unwrap();
        let index = effect.program.parameters.iter().position(|p| p.key.as_ref() == "gradient").unwrap();
        let Some(EffectValue::Gradient(ramp)) = effect.values.get(index) else {
            panic!("{} has no gradient", occurrence.name);
        };
        assert_eq!(ramp.stops.len(), original.stops.len(), "{}: {:?}", occurrence.name, ramp.stops);
        for (got, saved) in ramp.stops.iter().zip(&original.stops) {
            assert_eq!(got.position, saved.position, "{}", occurrence.name);
            assert!(
                got.color.rgba.iter().zip(saved.color.rgba).all(|(g, s)| (g - s).abs() * 65535.0 <= 1.0),
                "{}: {got:?} vs {saved:?}",
                occurrence.name
            );
        }
        for k in 0..=4096 {
            let t = k as f32 / 4096.0;
            let got = ramp.sample(t, space).unwrap().rgba;
            let saved = original.sample(t, space).unwrap().rgba;
            assert!(
                got.iter().zip(saved).all(|(g, s)| (g - s).abs() * 255.0 <= 0.05),
                "{} at {t}: {got:?} vs {saved:?}",
                occurrence.name
            );
        }
    }
    assert_eq!(saved_gradients(&export(artwork)), (first_map, grad));
}

#[test]
fn glow_modes_round_trip_as_photoshop_dodges_with_transparency_shapes_off() {
    let mut artwork = Artwork::new([4, 4]).unwrap();
    artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let color = artwork.compositions.get(artwork.root).unwrap().color;
    let light_opacity = f32::from(102u8) / 255.0;
    let mut layer = |name: &str, blend, opacity| {
        let ph = artwork.paint.insert(PortableId::random(), solid_paint_source([4, 4], color, [1.0, 0.8, 0.4, 0.5])).unwrap();
        let mut occurrence = Occurrence::new(OccurrenceContent::Paint(ph), name);
        occurrence.blend = blend;
        occurrence.opacity = opacity;
        artwork.occurrences.insert(PortableId::random(), occurrence).unwrap()
    };
    let (light, spark) = (layer("Light", LayerBlend::AddGlow, light_opacity), layer("Spark", LayerBlend::GlowDodge, 1.0));
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = vec![light, spark];

    let analysis = analyze_psd_export(&artwork).unwrap();
    assert_eq!(analysis.report.items, []);
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image([4, 4], RgbSpace::Srgb, SampleDepth::U8, [1.0, 0.8, 0.4, 0.5]),
        layers: BTreeMap::new(),
    };
    let (bytes, _) = export_psd_bytes(&artwork, &analysis, &mut bakes, &PsdExportOptions::default(), &AtomicBool::new(false)).unwrap();
    let parsed = PsdFile::from_bytes(&bytes).unwrap();
    let saved = |name: &str| {
        let rec = parsed.layers().iter().find(|r| r.name() == name).unwrap();
        (rec.blend_mode, rec.opacity, rec.fill_opacity(), rec.block(b"tsly").map(|block| block.data.clone()))
    };
    assert_eq!(saved("Light"), (psd_format::BlendMode::LinearDodge, 255, 102, Some(vec![0, 0, 0, 0])));
    assert_eq!(saved("Spark"), (psd_format::BlendMode::ColorDodge, 255, 255, Some(vec![0, 0, 0, 0])));

    let imported = import_psd_bytes(&bytes, "glow.psd", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
    assert!(imported.report.is_clean(), "{:?}", imported.report.items);
    let mut layers: Vec<_> = imported.document.artwork.occurrences.iter().map(|(_, _, o)| (o.name.to_string(), o.blend, o.opacity)).collect();
    layers.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(layers, [("Light".to_string(), LayerBlend::AddGlow, light_opacity), ("Spark".to_string(), LayerBlend::GlowDodge, 1.0)]);
}

fn noise_paint_source(domain: [u32; 2], seed: u32) -> PaintSource {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let desc = color.paint_descriptor();
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    let mut raster = RasterData::default();
    for ty in 0..domain[1].div_ceil(TILE_SIZE) {
        for tx in 0..domain[0].div_ceil(TILE_SIZE) {
            let mut tile = vec![255u8; (TILE_SIZE * TILE_SIZE * 4) as usize];
            fill_noise(&mut state, tile.as_chunks_mut::<4>().0);
            let key = TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] };
            raster.tiles.insert(key, RasterTile::backed(TileBlob::encode(desc, &tile).unwrap()));
        }
    }
    PaintSource {
        domain,
        raster: RasterRevision::backed(raster),
        base: None,
        operations: Arc::default(),
    }
}

fn fill_noise(state: &mut u32, pixels: &mut [[u8; 4]]) {
    for pixel in pixels {
        for sample in &mut pixel[..3] {
            *state ^= *state << 13;
            *state ^= *state >> 17;
            *state ^= *state << 5;
            *sample = *state as u8;
        }
    }
}

fn noise_source_image(extent: [u32; 2], seed: u32) -> Arc<SourceImage> {
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(RgbSpace::Srgb),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new(extent, interpretation, 64 * 1024 * 1024).unwrap();
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    let mut row = vec![255u8; extent[0] as usize * 4];
    for _ in 0..extent[1] {
        fill_noise(&mut state, row.as_chunks_mut::<4>().0);
        builder.push_row(&row).unwrap();
    }
    Arc::new(builder.finish().unwrap())
}

fn decoded_tile(paint: &PaintSource, coordinate: [u32; 2]) -> Vec<u8> {
    let data = paint.raster.try_data().unwrap().unwrap();
    let tile = data.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate }).unwrap();
    tile.wait_backing_cancellable(&AtomicBool::new(false)).unwrap().decode_on_worker().unwrap()
}

#[test]
fn export_holds_one_layer_of_encoded_pixels_at_a_time() {
    const MIB: u64 = 1024 * 1024;
    let extent = [2 * TILE_SIZE, 2 * TILE_SIZE];
    let layer_bytes = u64::from(extent[0] * extent[1]) * 3;
    let layers = 8u32;
    let mut artwork = Artwork::new(extent).unwrap();
    let entries = (0..layers)
        .map(|i| {
            let ph = artwork.paint.insert(PortableId::random(), noise_paint_source(extent, i + 1)).unwrap();
            let occurrence = Occurrence::new(OccurrenceContent::Paint(ph), format!("Noise {i}"));
            artwork.occurrences.insert(PortableId::random(), occurrence).unwrap()
        })
        .collect();
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;
    let analysis = analyze_psd_export(&artwork).unwrap();
    let mut bakes = PsdBakedAssets {
        composite: solid_source_image(extent, RgbSpace::Srgb, SampleDepth::U8, [0.0, 0.0, 0.0, 0.0]),
        layers: BTreeMap::new(),
    };

    let budget = layer_core::MemoryBudget::new();
    let room = 2 * MIB;
    assert!(layer_bytes < room && u64::from(layers) * layer_bytes > 2 * room);
    let _drain = budget.admit_import(budget.import_headroom_bytes() - room).unwrap();
    let options = PsdExportOptions { memory_budget: Some(budget.clone()), ..PsdExportOptions::default() };
    let (bytes, _) = export_psd_bytes(&artwork, &analysis, &mut bakes, &options, &AtomicBool::new(false)).unwrap();
    assert_eq!(budget.import_headroom_bytes(), room);

    assert_eq!(PsdFile::from_bytes(&bytes).unwrap().layers().len(), layers as usize);
    let imported = import_psd_bytes(&bytes, "noise.psd", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
    let artwork = &imported.document.artwork;
    let mut names: Vec<_> = artwork.occurrences.iter().map(|(_, _, o)| o.name.to_string()).collect();
    names.sort();
    assert_eq!(names, (0..layers).map(|i| format!("Noise {i}")).collect::<Vec<_>>());
    let noise = artwork.occurrences.iter().find(|(_, _, o)| o.name.as_ref() == "Noise 3").unwrap().2;
    let OccurrenceContent::Paint(ph) = noise.content else {
        panic!("expected paint");
    };
    let expected = noise_paint_source(extent, 4);
    assert_eq!(decoded_tile(artwork.paint.get(ph).unwrap(), [1, 1]), decoded_tile(&expected, [1, 1]));
}

struct NoiseBaker {
    composite: Arc<SourceImage>,
    extent: [u32; 2],
    baked: Vec<std::sync::Weak<SourceImage>>,
    most_alive: usize,
}

impl PsdBaker for NoiseBaker {
    fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError> {
        Ok(self.composite.clone())
    }

    fn bake(&mut self, _: &PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError> {
        let image = noise_source_image(self.extent, self.baked.len() as u32 + 1);
        self.baked.push(Arc::downgrade(&image));
        let alive = self.baked.iter().filter(|baked| baked.strong_count() > 0).count();
        self.most_alive = self.most_alive.max(alive);
        Ok(BakedLayerPixels { image, origin: [0, 0] })
    }
}

struct HeadroomWatch<'b> {
    out: std::io::Cursor<Vec<u8>>,
    budget: &'b layer_core::MemoryBudget,
    least: u64,
}

impl std::io::Write for HeadroomWatch<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.least = self.least.min(self.budget.import_headroom_bytes());
        self.out.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl std::io::Seek for HeadroomWatch<'_> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.out.seek(pos)
    }
}

#[test]
fn export_bakes_one_layer_at_a_time_within_the_budget() {
    const MIB: u64 = 1024 * 1024;
    let extent = [2 * TILE_SIZE, 2 * TILE_SIZE];
    let filters = 8;
    let mut artwork = Artwork::new(extent).unwrap();
    let ph = artwork.paint.insert(PortableId::random(), noise_paint_source(extent, 1)).unwrap();
    let paint = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(ph), "Paint")).unwrap();
    let mut entries: Vec<_> = (0..filters)
        .map(|i| {
            let mut blur = new_fx("gaussian_blur");
            blur.set("sigma", EffectValue::Number(2.0)).unwrap();
            let eh = artwork.effects.insert(PortableId::random(), EffectApplication::new(blur.program, blur.values, extent)).unwrap();
            let occurrence = Occurrence::new(OccurrenceContent::Effect(eh), format!("Blur {i}"));
            artwork.occurrences.insert(PortableId::random(), occurrence).unwrap()
        })
        .collect();
    entries.push(paint);
    let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;
    let analysis = analyze_psd_export(&artwork).unwrap();
    assert_eq!(analysis.bakes.len(), filters);
    let bake_bytes = noise_source_image(extent, 1).resident_bytes() as u64;
    let mut baker = NoiseBaker {
        composite: solid_source_image(extent, RgbSpace::Srgb, SampleDepth::U8, [0.0, 0.0, 0.0, 0.0]),
        extent,
        baked: Vec::new(),
        most_alive: 0,
    };

    let budget = layer_core::MemoryBudget::new();
    let room = 5 * MIB;
    assert!(filters as u64 * bake_bytes > room);
    let _drain = budget.admit_import(budget.import_headroom_bytes() - room).unwrap();
    let options = PsdExportOptions { memory_budget: Some(budget.clone()), ..PsdExportOptions::default() };
    let mut out = HeadroomWatch { out: std::io::Cursor::new(Vec::new()), budget: &budget, least: room };
    export_psd_to_writer(&artwork, &analysis, &mut baker, &options, &AtomicBool::new(false), &mut out).unwrap();
    assert_eq!(budget.import_headroom_bytes(), room);
    assert_eq!((baker.baked.len(), baker.most_alive), (filters, 1));

    let parsed = PsdFile::from_bytes(out.out.get_ref()).unwrap();
    let blur = parsed.layers().iter().find(|record| record.name() == "Blur 3").unwrap();
    let blur_bytes: u64 = blur.channels.iter().map(|channel| channel.data.len() as u64).sum();
    let held = room - out.least;
    assert!(held >= bake_bytes + blur_bytes, "{held} < {bake_bytes} + {blur_bytes}");
}
