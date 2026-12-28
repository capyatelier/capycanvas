use super::*;
pub(crate) fn scope(workers: usize) -> Scope {
    native::Coordinator::with_workers(workers, None)
        .unwrap()
        .scope()
        .unwrap()
}

pub(crate) fn requested<T>(scope: &Scope, recipe: &Deferred<T>, class: Class) -> bool {
    scope.with_queue(|q| {
        q.entries
            .get(&Key::Recipe(recipe.identity()))
            .is_some_and(|e| e.class <= class)
    })
}

pub(crate) fn queued_recipes(scope: &Scope) -> usize {
    scope.with_queue(|queue| {
        queue.refresh();
        queue.entries.iter().filter(|(key, entry)| matches!(key, Key::Recipe(_))
            && entry.demands.iter().any(|demand| demand.owner == scope.0.id)).count()
    })
}

pub(crate) fn demands(scope: &Scope, class: Class) -> std::collections::HashSet<usize> {
    scope.with_queue(|queue| {
        queue.refresh();
        queue.entries.iter().filter_map(|(key, entry)| match key {
            Key::Recipe(id) if entry.demands.iter().any(|d| d.owner == scope.0.id && d.class <= class) => Some(*id),
            _ => None,
        }).collect()
    })
}

pub(crate) fn ordered_demands(scope: &Scope, class: Class) -> Vec<usize> {
    scope.with_queue(|queue| {
        queue.refresh();
        let mut entries: Vec<_> = queue.entries.iter().filter_map(|(key, entry)| match key {
            Key::Recipe(id) if entry.class == class && entry.demands.iter().any(|d| d.owner == scope.0.id && d.class == class) => Some((entry.sequence, *id)),
            _ => None,
        }).collect();
        entries.sort_unstable();
        entries.into_iter().map(|(_, id)| id).collect()
    })
}

#[test]
fn startup_admits_glass_and_display_then_the_brush_then_the_edit_in_both_lighting_states() {
    let color = Default::default();
    let reference = crate::WgpuRasterizer::new_native_headless(color).unwrap();
    for lit in [false, true] {
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let document = if lit {
            let mut doc = crate::layer_tests::paper_shade::rough_gray_paper();
            crate::layer_tests::paper_shade::set_paper(&mut doc, &[(layer_core::paper::RELIEF, layer_core::EffectValue::Number(150.))]);
            doc
        } else {
            layer_core::Document::new(
                layer_core::PortableId::random(),
                64,
                64,
                layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
            )
        };
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let mut presenter = crate::ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8Unorm, crate::SdrSurfaceColor::Srgb).unwrap();
        let batch = renderer.compilation.batch();
        renderer.prepare_startup_with_presenter(&document, &brush, false, |r| {
            let _ = presenter.prepare_chrome(r);
        }).unwrap();
        let ordered = renderer.compilation.with_queue(|queue| {
            let mut entries: Vec<_> = queue.entries.iter().filter(|(_, e)| e.class.required()).collect();
            entries.sort_by_key(|(_, entry)| (entry.class, entry.sequence));
            entries.into_iter().map(|(key, entry)| (*key, entry.class)).collect::<Vec<_>>()
        });
        let first_brush = ordered.iter().position(|(_, c)| *c == Class::StartupBrush).expect("startup brush work queued");
        assert!(first_brush > 0, "lit={lit}: glass and display precede brush");
        assert!(ordered[..first_brush].iter().all(|(_, c)| *c == Class::Required));
        let edit: Vec<_> = renderer.native_edit.as_ref().unwrap().required_pipelines(document.composition().color.depth)
            .map(|pipe| (Key::Recipe(pipe.identity()), Class::Validation)).collect();
        assert!(!edit.is_empty() && ordered.ends_with(&edit), "lit={lit}: the edit follows the brush");
        assert!(ordered[first_brush..ordered.len() - edit.len()].iter().all(|(_, c)| *c == Class::StartupBrush));
        let backdrop = presenter.backdrop.as_ref().unwrap();
        for pipe in backdrop.pipelines().chain(backdrop.quarter_pipelines()) {
            assert!(requested(&renderer.compilation, pipe, Class::Required));
        }
        let lit_pipe = presenter.shown_pipeline(&renderer, lit);
        assert!(requested(&renderer.compilation, lit_pipe, Class::Required));
        assert!(renderer.startup.as_ref().unwrap().brush_remaining(&renderer.papers) > 0);
        drop(batch);
        drop(presenter);
        drop(renderer);
    }
    drop(reference);
    finish_shader_compiler_shutdown();
}

#[test]
fn startup_order_handles_overlapping_owners_cold_effects_promotion_and_brush_paper_switch() {
    let color = Default::default();
    let reference = crate::WgpuRasterizer::new_native_headless(color).unwrap();
    let mut renderer = crate::test_support::staged_renderer(&reference, color);
    let peer = renderer.compilation.0.coordinator.scope().unwrap();
    let shared_recipe = Deferred::new(|| 1u32);
    let mut document = layer_core::Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    crate::artwork_sample_tests::insert_effect(
        &mut document,
        layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),
        0,
    );
    let mut paper_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    paper_brush.grain = Some(layer_core::BrushGrain {
        texture: Some(layer_core::AssetId::from(layer_core::paper::paper_asset_id("rough").as_str())),
        depth: 0.4,
        scale: 1.0,
        ..layer_core::BrushGrain::default()
    });
    let mut presenter = crate::ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8Unorm, crate::SdrSurfaceColor::Srgb).unwrap();

    let batch = renderer.compilation.batch();
    let peer_batch = peer.batch();
    renderer.prepare_startup_with_presenter(&document, &paper_brush, false, |r| {
        let _ = presenter.prepare_chrome(r);
    }).unwrap();
    let old_gen = renderer.compilation.generation();
    let old_brush_ids: Vec<_> = ordered_demands(&renderer.compilation, Class::StartupBrush);
    assert!(!old_brush_ids.is_empty());
    let old_paper_id = renderer.startup.as_ref().unwrap().papers.first().map(|(_, id)| id.clone()).expect("paper brush requests paper");
    assert!(renderer.papers.requested(&old_paper_id));
    renderer.compilation.require_generation([&shared_recipe], Class::StartupBrush, old_gen);
    peer.require([&shared_recipe], Class::Required);
    assert!(requested(&renderer.compilation, &shared_recipe, Class::Required));

    let plain_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
    renderer.prepare_startup_with_presenter(&document, &plain_brush, false, |r| {
        let _ = presenter.prepare_chrome(r);
    }).unwrap();
    assert!(!renderer.papers.requested(&old_paper_id), "unstarted old-selection paper bake is retired on brush switch");
    assert!(requested(&peer, &shared_recipe, Class::Required), "shared owner demand survives generation advance");
    drop(peer_batch);
    drop(batch);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    crate::test_support::wait_startup(&mut renderer, deadline, |p| p.complete, format_args!("switched startup completes"));
    assert!(renderer.settled(), "renderer settles after retiring old unstarted paper bake");
    drop(presenter);
    drop(peer);
    drop(renderer);
    drop(reference);
    finish_shader_compiler_shutdown();
}

#[test]
fn startup_order_covers_open_transform_symmetry_dual_tips_watercolor_and_presenter_replacement() {
    let color = Default::default();
    let reference = crate::WgpuRasterizer::new_native_headless(color).unwrap();
    let mut renderer = crate::test_support::staged_renderer(&reference, color);
    let mut document = layer_core::Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let mirror = layer_core::RulerGeometry::Symmetry {
        center: layer_core::Point { x: 32., y: 32. },
        end: layer_core::Point { x: 32., y: 0. },
        mode: layer_core::SymmetryMode::Mirror,
        sections: 2,
    };
    document.artwork.guides.insert(
        layer_core::PortableId::random(),
        layer_core::Guides { rulers: vec![layer_core::Ruler::new(layer_core::PortableId::random(), mirror)] },
    ).unwrap();
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WetWatercolor);
    let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, strength: 1., ..Default::default() };
    second.brush.tip = layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET));
    brush.second_brush = Some(second);
    let mut presenter = crate::ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8Unorm, crate::SdrSurfaceColor::Srgb).unwrap();
    let batch = renderer.compilation.batch();
    renderer.prepare_startup_with_presenter(&document, &brush, true, |r| {
        let _ = presenter.prepare_chrome(r);
    }).unwrap();
    assert!(!ordered_demands(&renderer.compilation, Class::Required).is_empty());
    assert!(!ordered_demands(&renderer.compilation, Class::StartupBrush).is_empty());
    assert!(!ordered_demands(&renderer.compilation, Class::Ordered).is_empty(), "deferred watercolor kernels stay Ordered");
    let mut replacement = crate::ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba16Float, crate::SdrSurfaceColor::Srgb).unwrap();
    let _ = replacement.prepare_chrome(&renderer);
    let ordered = renderer.compilation.with_queue(|queue| {
        let mut entries: Vec<_> = queue.entries.iter().filter(|(_, e)| e.class.required()).collect();
        entries.sort_by_key(|(_, entry)| (entry.class, entry.sequence));
        entries.into_iter().map(|(key, entry)| (*key, entry.class)).collect::<Vec<_>>()
    });
    let first_brush = ordered.iter().position(|(_, c)| *c == Class::StartupBrush).unwrap();
    for pipe in replacement.backdrop.as_ref().unwrap().pipelines().chain(replacement.backdrop.as_ref().unwrap().quarter_pipelines()) {
        let pos = ordered.iter().position(|(k, _)| *k == Key::Recipe(pipe.identity())).unwrap();
        assert!(pos < first_brush, "replacement presenter glass admits ahead of queued StartupBrush");
    }
    drop(batch);
    drop(replacement);
    drop(presenter);
    drop(renderer);
    drop(reference);
    finish_shader_compiler_shutdown();
}

#[test]
fn a_panicking_wake_fails_its_owner_and_keeps_the_worker_running() {
    let compiler = scope(1);
    let healthy = compiler.0.coordinator.scope().unwrap();
    compiler.set_wake(Arc::new(|| panic!("host wake failure")));
    let recipe = Deferred::new(|| 17);
    compiler.require([&recipe], Class::Required);
    healthy.require([&recipe], Class::Required);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let error = loop {
        if let Err(error) = compiler.check() {
            break error;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert!(error.to_string().contains("host wake failure"));
    assert!(healthy.check().is_ok());
    let (completed, done) = std::sync::mpsc::channel();
    healthy.enqueue(Class::Required, move || {
        completed.send(()).unwrap();
        Ok(())
    });
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(recipe.ready());
}

#[test]
fn completed_and_cancelled_recipes_release_their_resources() {
    use crate::Compilation;
    for cancel in [false, true] {
        let coordinator = native::Coordinator::with_workers(1, None).unwrap();
        let scope = coordinator.scope().unwrap();
        scope.idle(!cancel, !cancel);
        let resource = Arc::new(());
        let released = Arc::downgrade(&resource);
        let recipe = Deferred::pipeline(move |_| Compilation::Ready(resource.clone()));
        scope.warm(&recipe, Class::Background, 0);
        drop(recipe);
        if cancel {
            drop(scope);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while released.upgrade().is_some() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            released.upgrade().is_none(),
            "coordinator retained recipe resources: cancel={cancel}"
        );
    }
}

#[test]
fn a_paused_required_declaration_blocks_optional_work_from_another_owner() {
    let mut queue = Queue::<()>::new(1);
    let required = queue.owner();
    let optional = queue.owner();
    queue.owners.get_mut(&required).unwrap().paused = 1;
    queue.submit(
        Key::Recipe(1),
        Demand {
            owner: required,
            generation: None,
            class: Class::Required,
            wait: true,
        },
        true,
        || (),
    );
    queue.submit(
        Key::Recipe(2),
        Demand {
            owner: optional,
            generation: None,
            class: Class::Background,
            wait: true,
        },
        true,
        || (),
    );
    assert!(queue.take(Instant::now(), true).is_none());
}

#[test]
fn final_shutdown_joins_a_pool_retained_by_the_device_cache() {
    use std::sync::mpsc;
    let coordinator = native::Coordinator::with_workers(1, None).unwrap();
    let scope = coordinator.scope().unwrap();
    let (entered, started) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    scope.enqueue(Class::Required, move || {
        entered.send(()).unwrap();
        held.recv_timeout(Duration::from_secs(10)).unwrap();
        finished.send(()).unwrap();
        Ok(())
    });
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(scope);
    let (joined, join_done) = mpsc::channel();
    let joining = std::thread::spawn(move || {
        finish_shader_compiler_shutdown();
        joined.send(()).unwrap();
    });
    let returned_while_compiling = join_done.recv_timeout(Duration::from_millis(100)).is_ok();
    release.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    joining.join().unwrap();
    drop(coordinator);
    finish_shader_compiler_shutdown();
    assert!(!returned_while_compiling);
}

#[test]
fn failed_shared_recipes_fail_once_without_failing_their_owners_and_never_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let scope = scope(1);
    let second = scope.0.coordinator.scope().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let recipe = Deferred::pipeline(move |_| -> crate::Compilation<()> {
        count.fetch_add(1, Ordering::Relaxed);
        panic!("shared compile failure");
    });
    let batch = scope.batch();
    scope.require([&recipe], Class::Required);
    second.require([&recipe], Class::Required);
    drop(batch);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while scope.pending() + second.pending() != 0 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(recipe.error().unwrap().contains("shared compile failure"));
    assert!(scope.check().is_ok());
    assert!(second.check().is_ok());
    let later = scope.0.coordinator.scope().unwrap();
    assert!(!later.require([&recipe], Class::Required));
    assert!(later.check().is_ok());
    assert_eq!(later.pending(), 0);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn permitted_factories_resolve_nested_recipes_and_restore_the_permit() {
    let scope = scope(1);
    let nested = Deferred::new(|| 17);
    let recipe = Deferred::new(move || *nested + 1);
    pollster::block_on(scope.prepare_all([&recipe])).unwrap();
    assert_eq!(*recipe, 18);
    assert!(!EXECUTING.get());
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scope.blocking(|| panic!("factory"))
    }));
    assert!(failure.is_err());
    assert!(!EXECUTING.get());
}

#[test]
fn factory_renderers_and_snapshot_devices_share_one_compilation_slot() {
    let renderer = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let factory = renderer.renderer_factory();
    let second = factory.rasterizer(Default::default()).unwrap();
    let device = factory.pipeline_device(Default::default());
    let snapshot = device.compilation().unwrap();
    assert!(Arc::ptr_eq(
        &renderer.compilation.0.coordinator,
        &second.compilation.0.coordinator
    ));
    assert!(Arc::ptr_eq(
        &renderer.compilation.0.coordinator,
        &snapshot.0.coordinator
    ));
}
