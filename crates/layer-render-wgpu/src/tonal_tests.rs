use super::*;
use crate::test_support::receive_request;
use layer_core::{
    Affine, SelectionMode,
    authored::{PortableId, SavedSelection},
    color::{
        ColorProfile, DocumentColor, RgbSpace, SampleDepth,
        source::{SourceBuilder, SourceChannels, SourceInterpretation},
    },
    tonal::TonalBand,
};
use layer_render::{
    RegionRequest, RegionResult, RegionSource, SelectionRefinement, TonalProbe, TonalRequest,
};
use std::sync::Arc;

fn receive(
    r: &mut WgpuRasterizer,
    source: RegionSource,
    bands: Vec<TonalBand>,
    invert: bool,
    probe: Option<TonalProbe>,
    previous: Option<Selection>,
) -> RegionResult {
    receive_request(
        r,
        RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, request_id: 73,
            contiguous: false,
            position: [0, 0],
            tolerance: 0.,
            refinement: Default::default(),
            limit: None,
            source: RegionSource::Tonal(Box::new(TonalRequest {
                source,
                bands,
                invert,
                probe,
            })),
            selection: Some(SelectionRefinement {
                resize: 0,
                mode: if previous.is_some() {
                    SelectionMode::Intersect
                } else {
                    SelectionMode::New
                },
                antialias: true,
                feather: 0.,
                previous: previous.map(Arc::new),
                source_to_document: Affine::IDENTITY,
                keep_canvas_edges: false,
            }),
        },
    )
}
fn byte(p: &layer_core::SelectionPixels, x: u32, y: u32) -> u8 {
    (p.words()[(y * p.extent()[0].div_ceil(4) + x / 4) as usize] >> ((x % 4) * 8)) as u8
}

#[test]
fn tonal_cache_preserves_alpha_and_tracks_artwork_not_selection_or_navigation() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    let mut builder = SourceBuilder::new(
        [3, 1],
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::F32,
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        },
        1024 * 1024,
    )
    .unwrap();
    builder
        .push_row(
            &[0f32, 0., 0., 1., 2., 2., 2., 0.5, 1., 1., 1., 1.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
    let mut layer = paint_document([3, 1], "HDR source");
    let root = layer.artwork.root;
    layer.artwork.compositions.get_mut(root).unwrap().color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    placement::set_source(&mut layer, Arc::new(builder.finish().unwrap()));
    let band = TonalBand {
        name: "HDR".into(),
        lower: Some(0.5),
        upper: None,
        falloff: [0.; 2],
    };
    let submit = |r: &mut WgpuRasterizer, layer: &Document, saved: Option<Selection>| {
        let mut document = layer.clone();
        if let Some(selection) = saved {
            let record = RecordChange::insert(&document.artwork.selections,SavedSelection {selection,});
            document.apply(layer_core::Edit::SavedSelection(record)).unwrap();
        }
        crate::test_support::submit_settled(r, FramePacket {
            view: ViewState { document_to_surface: [2., 0., 0., 2., 15., 15.], ..view() },
            ..packet(document.scene(), [3, 1])
        });
    };
    submit(&mut r, &layer, None);
    let first = receive(
        &mut r,
        RegionSource::Composite,
        vec![band.clone()],
        false,
        None,
        None,
    );
    assert_eq!(
        [
            byte(&first.pixels, 0, 0),
            byte(&first.pixels, 1, 0),
            byte(&first.pixels, 2, 0)
        ],
        [0, 128, 0]
    );
    assert!(r.regions.as_ref().unwrap().raw.tonal_cached());
    submit(
        &mut r,
        &layer,
        Some(Selection::pixels(first.pixels.clone())),
    );
    assert!(
        r.regions.as_ref().unwrap().raw.tonal_cached(),
        "Selection nodes and view changes keep raw artwork valid"
    );
    let cached = receive(
        &mut r,
        RegionSource::Composite,
        vec![band.clone()],
        false,
        Some(TonalProbe {
            bounds: [1, 0, 2, 1],
            point: true,
            quad: None,
        }),
        None,
    );
    assert_eq!(cached.pixels, first.pixels);
    assert!((cached.tonal_sample.unwrap().stops[0] - 1.).abs() < 0.00001);
    occurrence_mut(&mut layer).opacity = 0.5;
    submit(&mut r, &layer, None);
    assert!(!r.regions.as_ref().unwrap().raw.tonal_cached());
    let changed = receive(
        &mut r,
        RegionSource::Composite,
        vec![band],
        false,
        None,
        None,
    );
    assert_eq!(byte(&changed.pixels, 1, 0), 64);
}

#[test]
fn opaque_photo_cache_preserves_odd_rows_and_falls_back_for_opacity() {
    let extent = [259, 3];
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgb,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        },
        1024 * 1024,
    )
    .unwrap();
    for y in 0..extent[1] {
        let row: Vec<_> = (0..extent[0])
            .flat_map(|x| {
                if x == 0 || x == 258 {
                    [128; 3]
                } else {
                    [(x + y) as u8, (x * 7 + y) as u8, (x * 11 + y) as u8]
                }
            })
            .collect();
        builder.push_row(&row).unwrap();
    }
    let mut layer = paint_document(extent, "Opaque source");
    placement::set_source(&mut layer, Arc::new(builder.finish().unwrap()));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let submit = |r: &mut WgpuRasterizer, layer: &Document| {
        crate::test_support::submit_ready(r, FramePacket { view: view(), ..packet(layer.scene(), extent) })
        .unwrap()
    };
    submit(&mut r, &layer);
    let bands = vec![TonalBand {
        name: "Midrange".into(),
        lower: Some(-5.),
        upper: Some(-1.),
        falloff: [1.; 2],
    }];
    let cold = receive(
        &mut r,
        RegionSource::Composite,
        bands.clone(),
        false,
        None,
        None,
    )
    .pixels;
    let warm = receive(&mut r, RegionSource::Composite, bands, false, None, None).pixels;
    assert_eq!(warm, cold);
    assert_eq!(warm.bounds(), [0, 0, 259, 3]);
    occurrence_mut(&mut layer).opacity = 0.5;
    submit(&mut r, &layer);
    let all = vec![TonalBand {
        name: "All".into(),
        lower: None,
        upper: None,
        falloff: [0.; 2],
    }];
    let result = receive(
        &mut r,
        RegionSource::Composite,
        all.clone(),
        false,
        None,
        None,
    )
    .pixels;
    let cached = receive(&mut r, RegionSource::Composite, all, false, None, None).pixels;
    assert_eq!(result, cached);
    for y in 0..3 {
        for x in 0..259 {
            assert_eq!(byte(&cached, x, y), 128);
        }
    }
}

/// A generated photo-sized source: no artist files or Android application data.
#[test]
#[ignore = "61 MP hardware performance and recovery benchmark"]
fn tonal_61mp_performance() {
    let extent = [9504, 6336];
    let color = DocumentColor::default();
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgb,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        },
        512 * 1024 * 1024,
    )
    .unwrap();
    let mut row = vec![0u8; extent[0] as usize * 3];
    for y in 0..extent[1] {
        for (x, p) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let v = ((x as u32 * 13 + y * 7 + ((x as u32 ^ y) & 31)) % 256) as u8;
            p.copy_from_slice(&[v, v, v]);
        }
        builder.push_row(&row).unwrap();
    }
    let mut layer = paint_document(extent, "Generated 61 MP photograph");
    placement::set_source(&mut layer, Arc::new(builder.finish().unwrap()));
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_ready(&mut r, FramePacket { view: view(), reset_layers: true, ..packet(layer.scene(), extent) })
    .unwrap();
    let before = r.telemetry().resident_bytes;
    let mut held = Vec::new();
    let mut warm = Vec::new();
    for i in 0..7 {
        let started = std::time::Instant::now();
        let result = receive(
            &mut r,
            RegionSource::Composite,
            vec![TonalBand {
                name: "Benchmark".into(),
                lower: Some(-3.5 + i as f32 * 0.1),
                upper: Some(-0.5),
                falloff: [0.5; 2],
            }],
            false,
            None,
            None,
        );
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        if i >= 2 {
            warm.push(elapsed);
        }
        eprintln!(
            "TONAL_61MP run={i} total_ms={elapsed:.3} baseline_gpu_bytes={before} gpu_bytes={} region_bytes={} history_bytes={}",
            r.telemetry().resident_bytes,
            r.regions.as_ref().unwrap().storage_bytes(),
            result.pixels.words().len() * 4
        );
        assert_eq!(result.pixels.extent(), extent);
        held.push(result.pixels.clone());
        assert!(r.selection_clip.storage_bytes() <= 128 * 1024 * 1024);
        if i == 6 {
            let mut doc = layer.clone();
            doc.working.selection = Some(Selection::pixels(result.pixels));
            let saved = RecordChange::insert(&doc.artwork.selections,SavedSelection {
                selection: doc.working.selection.clone().unwrap(),
            });
            let saved_id = saved.id;
            doc.apply(layer_core::Edit::SavedSelection(saved)).unwrap();
            let capture = layer_core::Editor::new(doc.clone()).capture(0,doc.output().context.clone()).unwrap();
            let cancelled = std::sync::atomic::AtomicBool::new(false);
            let start = std::time::Instant::now();
            let mut output = Vec::new();
            let saved = layer_core::package::codec::PreparedPackage::prepare(&capture,None,&cancelled)
                .and_then(|prepared|prepared.write(&mut output,&cancelled));
            eprintln!(
                "TONAL_61MP recovery_ms={:.3} bytes={} result={saved:?}",
                start.elapsed().as_secs_f64() * 1000.,
                output.len()
            );
            saved.unwrap();
            {
                let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(output))).unwrap();
                let layer_core::package::codec::OpenOutcome::Candidate {artwork,..} =
                    layer_core::package::codec::open(backing,Default::default(),&cancelled).unwrap() else {panic!("recovery package must remain editable")};
                let reopened = Document::from_artwork(artwork).unwrap();
                reopened.validate(Default::default()).unwrap();
                let (_,_,saved) = reopened.artwork.selections.iter().find(|(_,id,_)|*id == saved_id).unwrap();
                assert_eq!(Some(&saved.selection),doc.working.selection.as_ref());
                let transfer = layer_core::package::transfer::PreparedTransfer::capture_with_selection(&capture,&doc.working.selection,&cancelled).unwrap();
                let (_,selection) = transfer.adopt_verified_with_selection(Default::default(),&cancelled).unwrap();
                assert_eq!(selection,doc.working.selection);
            }
        }
    }
    r.regions.as_mut().unwrap().raw.streaming_control = true;
    let mut controls = Vec::new();
    for i in 0..6 {
        let started = std::time::Instant::now();
        let result = receive(&mut r, RegionSource::Composite, vec![], false, None, None);
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        if i > 0 {
            controls.push(elapsed);
        }
        eprintln!("TONAL_61MP streaming_control run={i} total_ms={elapsed:.3}");
        assert_eq!(result.pixels.extent(), extent);
    }
    warm.sort_by(f64::total_cmp);
    controls.sort_by(f64::total_cmp);
    eprintln!(
        "TONAL_61MP warm_median_ms={:.3} streaming_median_ms={:.3} ratio={:.3}",
        warm[2],
        controls[2],
        warm[2] / controls[2]
    );
    assert!(
        warm[2] < controls[2] * 2.,
        "Tonal classification should remain close to the same hardware streaming path"
    );
    assert!(warm[2] < 350., "61 MP warm selection target is 350 ms");
    r.regions.as_mut().unwrap().raw.streaming_control = false;
    let started = std::time::Instant::now();
    let feathered = receive_request(
        &mut r,
        RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, request_id: 74,
            contiguous: false,
            position: [0, 0],
            tolerance: 0.,
            refinement: Default::default(),
            limit: None,
            source: RegionSource::Tonal(Box::new(TonalRequest {
                source: RegionSource::Composite,
                bands: vec![TonalBand::defaults()[2].clone()],
                invert: false,
                probe: None,
            })),
            selection: Some(SelectionRefinement {
                resize: 0,
                mode: SelectionMode::New,
                antialias: true,
                feather: 12.,
                previous: None,
                source_to_document: Affine::IDENTITY,
                keep_canvas_edges: false,
            }),
        },
    );
    eprintln!(
        "TONAL_61MP feather_12_ms={:.3}",
        started.elapsed().as_secs_f64() * 1000.
    );
    assert_eq!(feathered.pixels.extent(), extent);
    assert!(feathered.pixels.words().iter().any(|word| *word != 0));
}
#[test]
fn tonal_hdr_masks_and_probes_match_luminance_reference() {
    let extent = [259, 17]; // crosses a source tile and ends in a partial packed word
    let color = DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::F32,
    };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let pixel = |x: u32, y: u32| {
        let v = if x == 0 {
            0.
        } else {
            2f32.powf(x as f32 / 16. - 10.)
        };
        let alpha = match y {
            0 => 0.,
            1 => 0.5,
            _ => 1.,
        };
        if y >= 12 {
            [v * 0.25, v, v * 2., alpha]
        } else {
            [v, v, v, alpha]
        }
    };
    let mut source = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::F32,
            profile: ColorProfile::Builtin(color.space),
            profile_assumed: false,
        },
        1_000_000,
    )
    .unwrap();
    for y in 0..extent[1] {
        source
            .push_row(
                &(0..extent[0])
                    .flat_map(|x| pixel(x, y))
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
    }
    let mut layer = paint_document(extent, "HDR ramp");
    let root = layer.artwork.root;
    layer.artwork.compositions.get_mut(root).unwrap().color = color;
    placement::set_source(&mut layer, Arc::new(source.finish().unwrap()));
    crate::test_support::submit_ready(&mut r, FramePacket { view: view(), reset_layers: true, ..packet(layer.scene(), extent) })
    .unwrap();
    let bands = vec![
        TonalBand::defaults()[0].clone(),
        TonalBand {
            name: "Custom HDR".into(),
            lower: Some(1.),
            upper: Some(3.),
            falloff: [1., 2.],
        },
    ];
    for source in [RegionSource::Source(target(&layer)), RegionSource::Composite] {
        for invert in [false, true] {
            let p = receive(&mut r, source.clone(), bands.clone(), invert, None, None).pixels;
            let weights = color.space.to_xyz()[1];
            for y in 0..extent[1] {
                for x in 0..extent[0] {
                    let rgb = pixel(x, y);
                    let luminance = (0..3).map(|i| weights[i] * f64::from(rgb[i])).sum();
                    let c = bands
                        .iter()
                        .map(|b| b.coverage(luminance))
                        .fold(0., f64::max);
                    let expected = ((if invert { 1. - c } else { c }) * f64::from(rgb[3]) * 255.)
                        .round() as u8;
                    assert!(
                        byte(&p, x, y).abs_diff(expected) <= 1,
                        "{source:?} invert={invert} {x},{y}: {} expected {expected}",
                        byte(&p, x, y)
                    );
                }
            }
        }
    }
    let sample = receive(
        &mut r,
        RegionSource::Source(target(&layer)),
        bands.clone(),
        false,
        Some(TonalProbe {
            bounds: [160, 3, 165, 8],
            point: true,
            quad: None,
        }),
        None,
    )
    .tonal_sample
    .unwrap();
    let expected = ((160..165).map(|x| f64::from(pixel(x, 3)[0])).sum::<f64>() / 5.).log2();
    assert!((f64::from(sample.stops[0]) - expected).abs() < 1e-5);
    assert_eq!(sample.count, 25);
    let area = receive(
        &mut r,
        RegionSource::Source(target(&layer)),
        bands.clone(),
        false,
        Some(TonalProbe {
            bounds: [16, 3, 240, 8],
            point: false,
            quad: None,
        }),
        None,
    )
    .tonal_sample
    .unwrap();
    assert!((area.stops[0] - (-8.3125)).abs() < 0.07, "{area:?}");
    assert!((area.stops[1] - 4.25).abs() < 0.07, "{area:?}");
    assert!(
        receive(
            &mut r,
            RegionSource::Source(target(&layer)),
            bands.clone(),
            false,
            Some(TonalProbe {
                bounds: [10, 0, 15, 1],
                point: true,
                quad: None,
            }),
            None
        )
        .tonal_sample
        .is_none()
    );
    // A document rectangle becomes a quad in a rotated raw layer. Pixels
    // inside its bounding box but outside the actual footprint must not sample.
    let quad = [
        Point { x: 128., y: 3. },
        Point { x: 140., y: 7. },
        Point { x: 128., y: 11. },
        Point { x: 116., y: 7. },
    ];
    let mut values = Vec::new();
    for y in 3..11 {
        for x in 116..140 {
            let p = Point {
                x: x as f32 + 0.5,
                y: y as f32 + 0.5,
            };
            if (0..4).all(|i| {
                let a = quad[i];
                let b = quad[(i + 1) % 4];
                (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x) >= 0.
            }) {
                values.push((x as f32 / 16. - 10.) as f64);
            }
        }
    }
    values.sort_by(f64::total_cmp);
    for q in [quad, [quad[3], quad[2], quad[1], quad[0]]] {
        let sample = receive(
            &mut r,
            RegionSource::Source(target(&layer)),
            bands.clone(),
            false,
            Some(TonalProbe {
                bounds: [116, 3, 140, 11],
                point: false,
                quad: Some(q),
            }),
            None,
        )
        .tonal_sample
        .unwrap();
        assert_eq!(sample.count as usize, values.len());
        for (i, fraction) in [0.05, 0.95].into_iter().enumerate() {
            let rank = (fraction * (values.len() - 1) as f64).round() as usize;
            assert!(
                (f64::from(sample.stops[i]) - values[rank]).abs() < 0.1,
                "{sample:?}"
            );
        }
    }
    let previous = Selection::polygon(vec![
        Point { x: 128., y: 0. },
        Point { x: 259., y: 0. },
        Point { x: 259., y: 17. },
        Point { x: 128., y: 17. },
    ])
    .unwrap();
    let p = receive(
        &mut r,
        RegionSource::Source(target(&layer)),
        bands,
        false,
        None,
        Some(previous),
    )
    .pixels;
    assert_eq!(byte(&p, 10, 8), 0);
    assert_eq!(byte(&p, 192, 8), 255);
}

#[test]
fn tonal_sdr_native_painted_source_and_composite() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = Document::new(PortableId::random(),512,512,layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let gray = 0.007f32;
    let mut ink = dab([gray, gray, gray, 1.]);
    ink.center = Point { x: 300., y: 300. };
    let mut stroke = batch(target(&layer));
    stroke.damage = layer_core::Rect {
        min: Point::default(),
        max: Point { x: 512., y: 512. },
    };
    crate::test_support::submit_committed(&mut r, FramePacket {
        view: view(),
        dabs: &[ink],
        dab_batches: &[stroke],
        reset_layers: true,
        ..packet(layer.scene(), [512, 512])
    })
    .unwrap();
    let _ = receive(
        &mut r,
        RegionSource::Composite,
        vec![TonalBand::defaults()[4].clone()],
        false,
        None,
        None,
    );
    let _ = receive(&mut r, RegionSource::Composite, vec![], false, None, None);
    let bands = vec![TonalBand::defaults()[0].clone()];
    for source in [RegionSource::Source(target(&layer)), RegionSource::Composite] {
        let result = receive(
            &mut r,
            source.clone(),
            bands.clone(),
            false,
            Some(TonalProbe {
                bounds: [298, 298, 303, 303],
                point: true,
                quad: None,
            }),
            None,
        );
        assert!(
            byte(&result.pixels, 300, 300) > 240,
            "{source:?}: sample {:?} coverage {}",
            result.tonal_sample,
            byte(&result.pixels, 300, 300)
        );
    }
}
