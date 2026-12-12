use super::{clamp_damage_rects, frame_latencies, swapchain_image_count, PresentState};
use ash::vk;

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
