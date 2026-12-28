use super::{
    clamp_damage_rects, frame_latencies, swapchain_image_count, NativeSurfaceTextureMetadata,
    NativeSwapchain, PresentState, RetainedAcquire,
};
use alloc::{boxed::Box, vec::Vec};
use ash::vk;
use core::time::Duration;
use crate::{
    Adapter as _, CommandEncoder as _, Device as _, Instance as _, Queue as _, Surface as _,
};

#[test]
fn rejected_present_requires_reconfiguration_and_fence_retirement() {
    for (fault, expected) in [
        (
            vk::Result::ERROR_OUT_OF_DATE_KHR,
            crate::SurfaceError::Outdated,
        ),
        (
            vk::Result::ERROR_SURFACE_LOST_KHR,
            crate::SurfaceError::Lost,
        ),
    ] {
        for previously_presented in [false, true] {
            let mut state = PresentState::default();
            if previously_presented {
                state.complete(Ok(false), None).unwrap();
            }
            let mut pending = false;
            assert_eq!(
                state.complete(Err(fault), Some(&mut pending)),
                Err(expected.clone())
            );
            assert!(pending, "rejected presentation still enqueues its fence");
            assert_eq!(state.initialized, previously_presented);
            // Polling again cannot hide the error, even after every slot in the
            // shared presentation pool would have been visited.
            for _ in 0..8 {
                assert_eq!(state.check(), Err(expected.clone()));
            }
            // Reconfiguration creates a new swapchain with new image history.
            let replacement = PresentState::default();
            assert!(replacement.check().is_ok());
            assert!(!replacement.initialized);
        }
    }
}

#[test]
fn unqueued_present_failure_does_not_wait_for_an_unsignaled_fence() {
    for fault in [
        vk::Result::ERROR_OUT_OF_HOST_MEMORY,
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY,
        vk::Result::ERROR_DEVICE_LOST,
    ] {
        let mut state = PresentState::default();
        let mut pending = true;
        let error = state.complete(Err(fault), Some(&mut pending)).unwrap_err();
        assert!(matches!(error, crate::SurfaceError::Device(_)));
        assert!(
            !pending,
            "no present fence is guaranteed after this failure"
        );
        assert!(!state.initialized);
        assert_eq!(
            state.check(),
            Err(error),
            "failed presentation cannot reuse its semaphores"
        );
    }
}

#[test]
fn successful_and_suboptimal_presents_keep_the_acquisition_path_ready() {
    let mut state = PresentState::default();
    for suboptimal in [false, true, false] {
        let mut pending = false;
        assert_eq!(
            state.complete(Ok(suboptimal), Some(&mut pending)),
            Ok(suboptimal)
        );
        assert!(pending);
        assert!(state.initialized);
        assert!(state.check().is_ok());
    }
}

#[test]
fn clamp_damage_rects_clips_to_extent_and_drops_empty() {
    let extent = wgt::Extent3d { width: 200, height: 100, depth_or_array_layers: 1 };
    let rects = [
        wgt::SurfaceDamageRect { x: -10, y: -5, width: 30, height: 20 },
        wgt::SurfaceDamageRect { x: 180, y: 90, width: 50, height: 50 },
        wgt::SurfaceDamageRect { x: 250, y: 0, width: 10, height: 10 },
        wgt::SurfaceDamageRect { x: 10, y: 10, width: 0, height: 10 },
    ];
    let clamped = clamp_damage_rects(&rects, extent);
    assert_eq!(clamped.len(), 2);
    assert_eq!((clamped[0].offset.x, clamped[0].offset.y, clamped[0].extent.width, clamped[0].extent.height, clamped[0].layer), (0, 0, 20, 15, 0));
    assert_eq!((clamped[1].offset.x, clamped[1].offset.y, clamped[1].extent.width, clamped[1].extent.height, clamped[1].layer), (180, 90, 20, 10, 0));
}

#[test]
fn every_frame_in_flight_gets_an_image_beyond_those_the_presentation_engine_keeps() {
    let caps = |min_image_count, max_image_count| vk::SurfaceCapabilitiesKHR { min_image_count, max_image_count, ..Default::default() };
    assert_eq!(swapchain_image_count(2, &caps(2, 8)), 3, "a display that keeps one image");
    assert_eq!(swapchain_image_count(2, &caps(3, 64)), 4, "Android keeps the image on screen and the one it latched ahead");
    assert_eq!(swapchain_image_count(2, &caps(4, 0)), 5, "no upper limit");
    assert_eq!(swapchain_image_count(2, &caps(3, 3)), 3, "never past the surface's maximum");
    assert_eq!(frame_latencies(&caps(3, 64)), 1..=62);
    assert_eq!(frame_latencies(&caps(2, 0)), 1..=!0 - 1);
}

#[test]
fn present_state_retains_unsubmitted_buffered_discard_and_preserves_stronger_loss() {
    let mut state = PresentState::default();
    let acquired = RetainedAcquire { index: 2, slot: 1, suboptimal: true };
    assert_eq!(state.take_retained(), Ok(None));

    for _ in 0..8 {
        state.discard(false, acquired, true, true);
        assert!(!state.initialized);
        assert_eq!(state.take_retained(), Ok(Some(acquired)));
        assert_eq!(state.take_retained(), Ok(None));
    }

    state.discard(false, acquired, false, true);
    assert_eq!(state.take_retained(), Err(crate::SurfaceError::Outdated));

    let mut lost = PresentState::default();
    assert_eq!(
        lost.complete(Err(vk::Result::ERROR_SURFACE_LOST_KHR), None),
        Err(crate::SurfaceError::Lost)
    );
    lost.discard(false, acquired, false, false);
    assert_eq!(lost.take_retained(), Err(crate::SurfaceError::Lost));

    let mut device_lost = PresentState::default();
    let dev_err = device_lost
        .complete(Err(vk::Result::ERROR_DEVICE_LOST), None)
        .unwrap_err();
    device_lost.discard(false, acquired, true, false);
    assert_eq!(device_lost.take_retained(), Err(dev_err));
}

#[test]
fn shared_mode_discard_preserves_once_acquired_path_and_retires_submitted_writes() {
    let acquired = RetainedAcquire { index: 0, slot: 0, suboptimal: false };
    let mut state = PresentState::default();

    state.discard(true, acquired, true, true);
    assert_eq!(state.take_retained(), Ok(None));
    assert!(!state.initialized);

    let mut pending = false;
    assert_eq!(state.complete(Ok(false), Some(&mut pending)), Ok(false));
    assert!(pending && state.initialized);

    state.discard(true, RetainedAcquire { index: 0, slot: 1, suboptimal: false }, false, true);
    assert_eq!(state.take_retained(), Ok(None));

    state.discard(true, RetainedAcquire { index: 0, slot: 2, suboptimal: false }, false, false);
    assert_eq!(state.take_retained(), Err(crate::SurfaceError::Outdated));

    let mut first_failed = PresentState::default();
    first_failed.discard(true, acquired, false, true);
    assert_eq!(first_failed.take_retained(), Err(crate::SurfaceError::Outdated));
}

struct HeadlessSwapchainHarness {
    _instance: crate::vulkan::Instance,
    surface: crate::vulkan::Surface,
    device: crate::vulkan::Device,
    queue: crate::vulkan::Queue,
    fence: crate::vulkan::Fence,
    encoder: crate::vulkan::CommandEncoder,
    config: crate::SurfaceConfiguration,
    next_fence: u64,
}

impl HeadlessSwapchainHarness {
    fn open() -> Self {
        let instance = unsafe {
            crate::vulkan::Instance::init_with_callback(
                &crate::InstanceDescriptor {
                    name: "vulkan buffered discard test",
                    flags: wgt::InstanceFlags::VALIDATION,
                    memory_budget_thresholds: Default::default(),
                    backend_options: Default::default(),
                    telemetry: None,
                    display: None,
                },
                Some(Box::new(|args| {
                    args.extensions.push(ash::ext::headless_surface::NAME);
                })),
            )
        }
        .expect("Vulkan instance with VK_EXT_headless_surface");
        let headless = ash::ext::headless_surface::Instance::new(
            &instance.shared.entry,
            &instance.shared.raw,
        );
        let raw_surface = unsafe {
            headless.create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None)
        }
        .expect("headless Vulkan surface");
        let surface = instance.create_surface_from_vk_surface_khr(raw_surface, None);
        let adapters = unsafe { instance.enumerate_adapters(Some(&surface)) };
        let prefer_sw = std::env::var_os("LAYER_TEST_SOFTWARE_GPU").is_some();
        let exposed = adapters
            .into_iter()
            .find(|a| {
                let is_cpu = a.info.device_type == wgt::DeviceType::Cpu;
                (prefer_sw == is_cpu) && unsafe { a.adapter.surface_capabilities(&surface) }.is_some()
            })
            .expect("Vulkan adapter supporting headless surface");
        let caps = unsafe { exposed.adapter.surface_capabilities(&surface) }.expect("surface caps");
        assert!(surface.supports_identity_transform(&exposed.adapter).unwrap(), "headless Vulkan surface supports identity pre-transform");
        let format_caps = caps
            .formats
            .iter()
            .find(|f| f.color_spaces.contains(wgt::SurfaceColorSpaces::SRGB))
            .or_else(|| caps.formats.first())
            .expect("surface format");
        let color_space = [
            wgt::SurfaceColorSpace::Srgb,
            wgt::SurfaceColorSpace::ExtendedSrgbLinear,
            wgt::SurfaceColorSpace::DisplayP3,
            wgt::SurfaceColorSpace::ExtendedSrgb,
            wgt::SurfaceColorSpace::ExtendedDisplayP3,
            wgt::SurfaceColorSpace::Bt2100Pq,
            wgt::SurfaceColorSpace::Bt2100Hlg,
            wgt::SurfaceColorSpace::PassThrough,
        ]
        .into_iter()
        .find(|cs| cs.to_color_spaces().is_some_and(|flag| format_caps.color_spaces.contains(flag)))
        .expect("surface color space");
        let opened = unsafe {
            exposed.adapter.open(
                wgt::Features::empty(),
                &wgt::Limits::downlevel_defaults(),
                &wgt::MemoryHints::MemoryUsage,
            )
        }
        .expect("open Vulkan device");
        let config = crate::SurfaceConfiguration {
            maximum_frame_latency: (*caps.maximum_frame_latency.end()).min(2).max(*caps.maximum_frame_latency.start()),
            present_mode: wgt::PresentMode::Fifo,
            composite_alpha_mode: caps.composite_alpha_modes[0],
            format: format_caps.format,
            color_space,
            extent: wgt::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 },
            usage: wgt::TextureUses::COLOR_TARGET,
            view_formats: Vec::new(),
        };
        unsafe { surface.configure(&opened.device, &config) }.expect("configure headless swapchain");
        let fence = unsafe { opened.device.create_fence() }.expect("create fence");
        let encoder = unsafe {
            opened.device.create_command_encoder(&crate::CommandEncoderDescriptor {
                label: Some("buffered discard test encoder"),
                queue: &opened.queue,
            })
        }
        .expect("create command encoder");
        Self {
            _instance: instance,
            surface,
            device: opened.device,
            queue: opened.queue,
            fence,
            encoder,
            config,
            next_fence: 0,
        }
    }

    fn with_swapchain<R>(&self, f: impl FnOnce(&NativeSwapchain) -> R) -> R {
        let guard = self.surface.swapchain.read();
        let sc = guard.as_ref().expect("configured swapchain").as_any().downcast_ref::<NativeSwapchain>().expect("NativeSwapchain");
        f(sc)
    }

    fn submit_transition(&mut self, texture: &crate::vulkan::SurfaceTexture) -> u64 {
        self.next_fence += 1;
        let value = self.next_fence;
        unsafe {
            self.encoder.begin_encoding(Some("transition")).expect("begin encoding");
            self.encoder.transition_textures(core::iter::once(crate::TextureBarrier {
                texture: &texture.texture,
                range: wgt::ImageSubresourceRange::default(),
                usage: crate::StateTransition {
                    from: wgt::TextureUses::UNINITIALIZED,
                    to: wgt::TextureUses::PRESENT,
                },
            }));
            let cmd = self.encoder.end_encoding().expect("end encoding");
            self.queue.submit(&[&cmd], &[texture], (&self.fence, value)).expect("submit");
            assert!(self.device.wait(&self.fence, value, Some(Duration::from_secs(5))).expect("wait"));
            self.encoder.reset_all(core::iter::once(cmd));
        }
        value
    }

    fn teardown(self) {
        unsafe {
            if self.next_fence > 0 {
                let _ = self.device.wait(&self.fence, self.next_fence, Some(Duration::from_secs(5)));
            }
            self.surface.unconfigure(&self.device);
            drop(self.encoder);
            self.device.destroy_fence(self.fence);
        }
    }
}

#[test]
fn unsubmitted_buffered_discard_reissues_without_exhausting_pool_or_crediting_present() {
    let mut h = HeadlessSwapchainHarness::open();
    let pool_len = h.with_swapchain(|sc| sc.images.len());
    assert!(pool_len >= 2, "expected buffered swapchain pool, got {pool_len}");

    let first = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("initial acquire");
    let first_index = first.texture.index;
    let first_slot = first
        .texture
        .metadata
        .as_any()
        .downcast_ref::<NativeSurfaceTextureMetadata>()
        .unwrap()
        .slot;
    let mut prev_identity = first.texture.texture.identity;
    let next_idx_after_first = h.with_swapchain(|sc| sc.next_acquire_index);
    assert_eq!(first.texture.buffer_age, 0);

    unsafe { h.surface.discard_texture(first.texture) };

    let discards = pool_len * 4 + 4;
    let mut kept = None;
    for round in 0..discards {
        let reissued = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
            .unwrap_or_else(|e| panic!("reissue {round}/{discards} failed after unsubmitted discard: {e:?}"));
        let meta = reissued
            .texture
            .metadata
            .as_any()
            .downcast_ref::<NativeSurfaceTextureMetadata>()
            .unwrap();
        assert_eq!(reissued.texture.index, first_index, "round {round}: must reissue same swapchain image");
        assert_eq!(meta.slot, first_slot, "round {round}: must reuse same acquire semaphore slot");
        assert_ne!(reissued.texture.texture.identity, prev_identity, "round {round}: must issue fresh texture identity");
        assert_eq!(reissued.texture.buffer_age, 0, "round {round}: discard carries no presentation credit");
        assert!(meta.acquire_semaphores.lock().should_wait_for_acquire, "round {round}: acquire wait must remain armed");
        assert_eq!(meta.present_semaphores.lock().present_index, 0, "round {round}: no present signal recorded");
        assert_eq!(h.with_swapchain(|sc| sc.next_acquire_index), next_idx_after_first, "round {round}: must not advance acquire slot");
        assert_eq!(h.with_swapchain(|sc| sc.frame_generation), 0, "round {round}: frame_generation must not advance");
        prev_identity = reissued.texture.texture.identity;
        if round + 1 == discards {
            kept = Some(reissued);
        } else {
            unsafe { h.surface.discard_texture(reissued.texture) };
        }
    }

    let final_tex = kept.unwrap();
    h.submit_transition(&final_tex.texture);
    unsafe { h.queue.present(&h.surface, final_tex.texture) }.expect("present after repeated unsubmitted discards");
    assert_eq!(h.with_swapchain(|sc| sc.frame_generation), 1);
    assert_eq!(h.with_swapchain(|sc| sc.image_last_presented[first_index as usize]), 1);

    let second = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("next acquire after present");
    let second_index = second.texture.index;
    let second_age = second.texture.buffer_age;
    let second_slot = second
        .texture
        .metadata
        .as_any()
        .downcast_ref::<NativeSurfaceTextureMetadata>()
        .unwrap()
        .slot;
    let second_id = second.texture.texture.identity;
    let next_idx_after_second = h.with_swapchain(|sc| sc.next_acquire_index);
    assert_ne!(second_slot, first_slot, "fresh acquire advances to next slot");
    unsafe { h.surface.discard_texture(second.texture) };

    let second_reissued = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("reissue second image");
    assert_eq!(second_reissued.texture.index, second_index);
    assert_eq!(second_reissued.texture.buffer_age, second_age);
    assert_ne!(second_reissued.texture.texture.identity, second_id);
    assert_eq!(h.with_swapchain(|sc| sc.next_acquire_index), next_idx_after_second);
    h.submit_transition(&second_reissued.texture);
    unsafe { h.queue.present(&h.surface, second_reissued.texture) }.expect("second present");
    assert_eq!(h.with_swapchain(|sc| sc.frame_generation), 2);

    let third = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("third acquire before reconfigure");
    unsafe { h.surface.discard_texture(third.texture) };
    unsafe { h.surface.configure(&h.device, &h.config) }
        .expect("reconfigure while unsubmitted discard is retained must release cleanly");
    let fresh = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("acquire after reconfigure");
    unsafe { h.surface.discard_texture(fresh.texture) };
    h.teardown();
}

#[test]
fn submitted_buffered_discard_latches_outdated_and_recovers_on_reconfigure() {
    let mut h = HeadlessSwapchainHarness::open();
    let acquired = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("acquire before submit");
    h.submit_transition(&acquired.texture);
    unsafe { h.surface.discard_texture(acquired.texture) };

    let next = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) };
    assert!(
        matches!(next, Err(crate::SurfaceError::Outdated)),
        "submitted buffered discard must latch Outdated before next acquire, got {next:?}"
    );

    unsafe { h.surface.configure(&h.device, &h.config) }.expect("reconfigure after submitted discard");
    let recovered = unsafe { h.surface.acquire_texture(Some(Duration::from_millis(200)), &h.fence) }
        .expect("acquire after reconfigure");
    h.submit_transition(&recovered.texture);
    unsafe { h.queue.present(&h.surface, recovered.texture) }.expect("present after recovery");
    h.teardown();
}
