//! Cropped file-worker capture must restore source-local backing off the canvas.
use super::*;
use layer_core::CoverageSnapshot;

#[test]
fn snapshot_placed_photo_crops_restore_off_canvas_paint_and_linked_mask() {
    let color = DocumentColor {
        space: RgbSpace::DisplayP3,
        depth: SampleDepth::U16,
    };
    let extent = [1025, 769];
    let mut document = source_document(color, extent);
    let paint_id = paint_id(&document);
    let owner = paint_occurrence(&document);
    let interpretation = document.artwork.paint.get(paint_id).unwrap()
        .base
        .as_ref()
        .unwrap().image.storage()
        .interpretation
        .clone();
    let mut builder = SourceBuilder::new(extent, interpretation, 16 * 1024 * 1024).unwrap();
    for _ in 0..extent[1] {
        builder
            .push_row(&vec![255; extent[0] as usize * 8])
            .unwrap();
    }
    document.artwork.paint.get_mut(paint_id).unwrap().base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().size = [321, 257];
    document.artwork.occurrences.get_mut(owner).unwrap().offset = [-5, 11];
    let mut paint = RasterData::default();
    let codes: Vec<_> = [32768u16, 0, 0, 65535]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    paint.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [3, 2],
        },
        RasterTile::backed(
            TileBlob::encode(color.paint_descriptor(), &codes.repeat(65536)).unwrap(),
        ),
    );
    document.artwork.paint.get_mut(paint_id).unwrap().raster = RasterRevision::backed(paint);
    let mut mask = CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(), extent, [0, 0]);
    let mut coverage = RasterData::default();
    coverage.tiles.insert(
        TileKey {
            plane: RasterPlane::Mask,
            coordinate: [3, 2],
        },
        RasterTile::backed(
            TileBlob::encode(
                color.coverage_descriptor(),
                &16384u16.to_le_bytes().repeat(65536),
            )
            .unwrap(),
        ),
    );
    mask.source.raster = RasterRevision::backed(coverage);
    document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
    document.artwork.occurrences.get_mut(owner).unwrap().mask = Some(mask.use_);
    let group = add_group(&mut document, vec![owner], 0);
    document.artwork.occurrences.get_mut(group).unwrap().offset = [15, -9];

    for offset in [[-700, -450], [-900, -600], [-560, -300]] {
        document.artwork.occurrences.get_mut(owner).unwrap().offset = offset;
        document.validate(Default::default()).unwrap();
        let source = document.artwork.paint.get(paint_id).unwrap().base.clone();
        let inverse = Affine::translation(Point { x: -(offset[0] + 15) as f32, y: -(offset[1] - 9) as f32 });
        let mut capture =
            capture(document.clone()).unwrap();
        let mut painted = 0;
        // Visit distant windows and then return to force retirement/restoration.
        for rect in [
            [0, 0, 321, 257],
            [240, 145, 65, 75],
            [20, 125, 70, 110],
            [0, 0, 37, 41],
            [240, 145, 65, 75],
        ] {
            let pixels = capture.read_region(rect).unwrap();
            for y in 0..rect[3] {
                for x in 0..rect[2] {
                    let local = inverse.map(Point {
                        x: (x + rect[0]) as f32 + 0.5,
                        y: (y + rect[1]) as f32 + 0.5,
                    });
                    if [0., 768., 1024., 1025.]
                        .iter()
                        .any(|v| (local.x - v).abs() < 3.)
                        || [0., 512., 768., 769.]
                            .iter()
                            .any(|v| (local.y - v).abs() < 3.)
                    {
                        continue;
                    }
                    let inside = local.x > 0. && local.y > 0. && local.x < 1025. && local.y < 769.;
                    let overridden = inside
                        && local.x > 768.
                        && local.x < 1024.
                        && local.y > 512.
                        && local.y < 768.;
                    let expected = if overridden {
                        painted += 1;
                        let coverage = 16384. / 65535.;
                        // Native U16 paint stores encoded document RGB. Display
                        // P3 uses the sRGB transfer; capture returns linear RGB.
                        let red = ((32768.0_f32 / 65535. + 0.055) / 1.055).powf(2.4);
                        [red * coverage, 0., 0., coverage]
                    } else if inside {
                        [1.; 4]
                    } else {
                        [0.; 4]
                    };
                    let actual = pixels[(y * rect[2] + x) as usize];
                    assert!(
                        actual
                            .iter()
                            .zip(expected)
                            .all(|(a, b)| (*a - b).abs() < 2e-6),
                        "offset={offset:?} rect={rect:?} local={local:?}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }
        assert!(painted > 100);
        assert_eq!(document.artwork.paint.get(paint_id).unwrap().base, source);
        assert!(capture.renderer.scale_display.is_none());
        assert!(crate::scene::scale::tests::source_textures(&capture.renderer,SourceTarget::Paint(paint_id),None).is_empty());
    }
}

#[test]
fn snapshot_export_does_not_bypass_an_offset_source_that_matches_the_canvas_extent() {
    let color = DocumentColor {
        space: RgbSpace::DisplayP3,
        depth: SampleDepth::U16,
    };
    let mut document = source_document(color, [33, 17]);
    let owner = paint_occurrence(&document);
    let target = document.artwork.paint.get(paint_id(&document)).unwrap()
        .base
        .as_ref()
        .unwrap().image.storage()
        .interpretation
        .clone();
    document.artwork.occurrences.get_mut(owner).unwrap().offset = [7, -3];
    let mut capture = capture(document).unwrap();
    assert!(
        capture.identity_source().is_none(),
        "source passthrough must honor the layer offset"
    );
    let mut png = Vec::new();
    capture
        .output().write_png(&mut png, &target, Default::default(), None)
        .unwrap();
    let exported = decode(png);
    let bytes = raw_rows(&exported);
    let alpha = |x: usize, y: usize| {
        u16::from_le_bytes(
            bytes[(y * 33 + x) * 8 + 6..(y * 33 + x) * 8 + 8]
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(exported.extent, [33, 17]);
    assert_eq!(
        alpha(3, 8),
        0,
        "translation reveals transparent pixels on the left"
    );
    assert_eq!(
        alpha(15, 15),
        0,
        "translation reveals transparent pixels below the source"
    );
    assert_eq!(alpha(15, 8), 65535, "the offset image remains visible");
}

#[test]
fn snapshot_bounds_preserve_clipped_fills_when_the_capture_domain_expands() {
    let mut document = Document::new(PortableId::random(), 128, 128,
        layer_core::DocumentNames {paint:"Layer".into(),paper:"Paper".into()});
    hide_paper(&mut document);
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source([16;2], |_,_| [255;4])).into()));
    let base = paint_occurrence(&document);
    document.artwork.occurrences.get_mut(base).unwrap().offset = [-8, -8];
    let fill = insert_effect(&mut document, EffectInstance::new(crate::tests::fixture("solid_color").program()), 0);
    document.artwork.occurrences.get_mut(fill).unwrap().attachment = layer_core::Attachment::Clip;
    refresh(&mut document);
    assert_eq!(document.scene().clipping_base(fill), Some(base));
    let expected = layer_core::Rect {min:Point {x:-8.,y:-8.},max:Point {x:8.,y:8.}};
    let bounds = |document:&Document,scope| pollster::block_on(gpu().content_bounds(
        layer_core::ContentBoundsRequest::new(document,scope),Default::default())).unwrap();
    assert_eq!(bounds(&document,layer_core::ContentScope::Visible),expected);
    let group = add_group(&mut document,vec![fill,base],0);
    assert_eq!(document.scene().clipping_base(fill), Some(base));
    assert_eq!(bounds(&document,layer_core::ContentScope::PlacedTarget(group)),expected);
}

#[test]
fn snapshot_bounds_measure_vector_layers_with_offsets_strokes_and_groups() {
    use layer_core::authored::vector::{Fill, ItemId, LiveShape, Paint, PaintEntry, PathItem, Record, ShapeKind, Stroke, Style, VectorObject};
    let mut document = Document::new(PortableId::random(), 128, 128,
        layer_core::DocumentNames { paint: "Layer".into(), paper: "Paper".into() });
    hide_paper(&mut document);
    let shape = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [20., 30.], size: [20., 16.], rotation: 0. };
    let color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.3, 0.8, 1.]).unwrap();
    let style = Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(color), unknown: None }),
        PaintEntry::Stroke(Stroke::new(Paint::color(color), 6.)),
    ]);
    let item = PathItem::new(ItemId(1), Arc::new(shape.geometry().unwrap()), Arc::new(style));
    let (_, edit) = document.create_vector_layer_edit("Vector", VectorObject::from_records(vec![Record::Path(item)]), None, 0).unwrap();
    document.apply(edit).unwrap();
    let vec_occ = document.scene().order().iter().copied().find(|&h| document.scene().vector_layer(h).is_some()).unwrap();
    document.artwork.occurrences.get_mut(vec_occ).unwrap().offset = [-15, 10];
    let group = add_group(&mut document, vec![vec_occ], 0);
    document.artwork.occurrences.get_mut(group).unwrap().offset = [5, -4];
    refresh(&mut document);

    let expected = layer_core::Rect { min: Point { x: -3., y: 25. }, max: Point { x: 24., y: 48. } };
    let bounds = |doc: &Document, scope| pollster::block_on(gpu().content_bounds(
        layer_core::ContentBoundsRequest::new(doc, scope), Default::default())).unwrap();
    assert_eq!(bounds(&document, layer_core::ContentScope::Visible), expected);
    assert_eq!(bounds(&document, layer_core::ContentScope::PlacedTarget(vec_occ)), expected);
    assert_eq!(bounds(&document, layer_core::ContentScope::PlacedTarget(group)), expected);

    let vh = document.scene().vector_handle(vec_occ).unwrap();
    let mut hidden_item = document.artwork.vectors.get(vh).unwrap().paths().next().unwrap().1.clone();
    hidden_item.hidden = true;
    *document.artwork.vectors.get_mut(vh).unwrap() = VectorObject::from_records(vec![Record::Path(hidden_item)]);
    refresh(&mut document);
    assert!(bounds(&document, layer_core::ContentScope::PlacedTarget(vec_occ)).is_empty());
}

#[test]
fn snapshot_bounds_align_target_measures_visible_linked_mask_and_ignores_shadow_selection_unlinked_and_folder_masks() {
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    let mut document = Document::new(PortableId::random(), 128, 128,
        layer_core::DocumentNames { paint: "Sticker".into(), paper: "Paper".into() });
    hide_paper(&mut document);
    let sticker = paint_occurrence(&document);
    let sticker_paint = paint_id(&document);

    let interp = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(RgbSpace::Srgb),
        profile_assumed: false,
    };
    let mut img = SourceBuilder::new([44, 40], interp, 1 << 20).unwrap();
    for _ in 0..40 {
        let mut row = Vec::with_capacity(44 * 4);
        for x in 0..44 {
            if x < 40 { row.extend_from_slice(&[200, 40, 40, 255]); }
            else { row.extend_from_slice(&[200, 40, 40, 1]); }
        }
        img.push_row(&row).unwrap();
    }
    document.artwork.paint.get_mut(sticker_paint).unwrap().base = Some(layer_core::authored::PaintBase {
        image: Arc::new(img.finish().unwrap()).into(),
        offset: [20, 20],
        policy: layer_core::authored::PaintBasePolicy::SourceProfile,
    });

    let mask_pixels = |doc: &Document, x0: u32, y0: u32, x1: u32, y1: u32| {
        let mut tile = vec![0u8; (PAGE_SIZE * PAGE_SIZE) as usize];
        for y in y0..y1 {
            for x in x0..x1 {
                tile[(y * PAGE_SIZE + x) as usize] = 255;
            }
        }
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] },
            RasterTile::backed(TileBlob::encode(doc.composition().color.coverage_descriptor(), &tile).unwrap()),
        );
        let mut mask = CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), [128, 128], [0, 0]);
        mask.source.default_coverage = 0.;
        mask.source.raster = RasterRevision::backed(raster);
        mask
    };

    let sticker_mask = mask_pixels(&document, 28, 24, 52, 56);
    document.artwork.coverage.insert(PortableId::random(), sticker_mask.source).unwrap();
    document.artwork.occurrences.get_mut(sticker).unwrap().mask = Some(sticker_mask.use_);

    let mut blur = layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("gaussian_blur").unwrap().program());
    blur.set("sigma", layer_core::EffectValue::Number(12.)).unwrap();
    let blur_occ = insert_effect(&mut document, blur, 0);
    document.artwork.occurrences.get_mut(blur_occ).unwrap().attachment = layer_core::Attachment::Effect;

    document.working.selection = Some(Selection::polygon(vec![
        Point { x: 96., y: 96. }, Point { x: 120., y: 96. }, Point { x: 120., y: 120. }, Point { x: 96., y: 120. },
    ]).unwrap());
    refresh(&mut document);

    let bounds = |doc: &Document, scope| pollster::block_on(gpu().content_bounds(
        layer_core::ContentBoundsRequest::new(doc, scope), Default::default())).unwrap();

    let placed = bounds(&document, layer_core::ContentScope::PlacedTarget(sticker));
    let aligned = bounds(&document, layer_core::ContentScope::AlignTarget(sticker));
    assert_eq!(aligned, layer_core::Rect { min: Point { x: 28., y: 24. }, max: Point { x: 52., y: 56. } });
    assert!(placed.min.x < aligned.min.x && placed.max.x > aligned.max.x, "PlacedTarget includes blur halo: placed={placed:?} aligned={aligned:?}");
    let target_scope = document.scene().source_target(sticker).unwrap();
    assert!(bounds(&document, layer_core::ContentScope::Target(target_scope)).is_empty(), "Target is cropped by the distant pixel selection");

    let folder = add_group(&mut document, vec![blur_occ, sticker], 0);
    document.artwork.occurrences.get_mut(folder).unwrap().offset = [10, -4];
    let folder_mask = mask_pixels(&document, 0, 0, 42, 42);
    document.artwork.coverage.insert(PortableId::random(), folder_mask.source).unwrap();
    document.artwork.occurrences.get_mut(folder).unwrap().mask = Some(folder_mask.use_);
    refresh(&mut document);

    assert_eq!(
        bounds(&document, layer_core::ContentScope::AlignTarget(sticker)),
        layer_core::Rect { min: Point { x: 38., y: 20. }, max: Point { x: 62., y: 52. } }
    );
    assert_eq!(
        bounds(&document, layer_core::ContentScope::AlignTarget(folder)),
        layer_core::Rect { min: Point { x: 38., y: 20. }, max: Point { x: 52., y: 38. } }
    );

    document.artwork.occurrences.get_mut(sticker).unwrap().mask.as_mut().unwrap().linked = false;
    document.artwork.occurrences.get_mut(sticker).unwrap().offset = [-35, 0];
    refresh(&mut document);
    assert_eq!(
        bounds(&document, layer_core::ContentScope::AlignTarget(sticker)),
        layer_core::Rect { min: Point { x: -5., y: 16. }, max: Point { x: 39., y: 56. } }
    );
}
