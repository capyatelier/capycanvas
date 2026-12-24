use super::*;

#[test]
fn generated_pixels_do_not_signal_readiness_before_upload() {
    let mut masks = Masks(vec![Mask {
        id: AssetId::from("test:tip"),
        pixels: Deferred::new(|| {
            std::sync::Mutex::new(Some(Ok(PreparedMask {
                width: 1,
                height: 1,
                pixels: vec![255].into(),
                outline: None,
            })))
        }),
        requested: true,
        uploaded: false,
    }]);
    crate::compile::execute(||masks.0[0].pixels.compile());
    assert!(!masks.ready());
    assert_eq!(masks.take_ready().unwrap().len(), 1);
    assert!(masks.ready());
    assert!(masks.take_ready().unwrap().is_empty());
}

#[test]
fn brush_tips_are_generated_while_an_unrelated_pipeline_is_still_compiling() {
    let compiler = crate::compile::tests::scope(2);
    let (entered, started) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let pipeline = Deferred::pipeline(move |_| {
        entered.send(()).unwrap();
        let _ = held.recv();
        Compilation::Ready(())
    });
    compiler.require([&pipeline], startup::BRUSH);
    started.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    let style = layer_render::DabStyle::for_brush(
        &layer_core::default_brush(layer_core::DefaultBrushPreset::GouacheFlat), layer_core::StrokeTool::Brush);
    let mut masks = Masks::new();
    masks.style(&compiler, &style, startup::BRUSH);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut generated = Vec::new();
    while !masks.ready() {
        generated.extend(masks.take_ready().unwrap().into_iter().map(|(id, _)| id));
        assert!(std::time::Instant::now() < deadline, "Gouache's tip waited for a compile it does not use");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(generated.contains(&AssetId::from(layer_core::tip_masks::GOUACHE_FLAT_NATURAL_TIP_ASSET)), "{generated:?}");
    assert!(!pipeline.ready());
    release.send(()).unwrap();
}
