pub use layer_canvas_host::platform::CanvasPlatform;
use layer_canvas_host::platform::InkPresentation;

pub fn platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::VULKAN;
            descriptor
        },
        hdr_color_space: (
            wgpu::SurfaceColorSpaces::PASS_THROUGH,
            wgpu::SurfaceColorSpace::PassThrough,
        ),
        presentation_refusal,
        configure_surface: |config, _| {
            config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
            config.present_mode = wgpu::PresentMode::Mailbox;
        },
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns: crate::clock::monotonic_ns,
        thread_cpu_ms: Some(crate::clock::thread_cpu_ms),
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: InkPresentation::Retained,
    }
}

fn presentation_refusal(caps: &wgpu::SurfaceCapabilities) -> Option<String> {
    if !caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
        Some("Wayland swapchain requires premultiplied alpha for rounded corners".into())
    } else if !caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
        Some("The Wayland canvas requires Vulkan mailbox presentation".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_admits_wayland_surfaces_with_mailbox_premultiplied_alpha_and_an_eight_bit_format() {
        use wgpu::{SurfaceColorSpaces as Spaces, TextureFormat as Format};
        let caps = |color_spaces: Spaces, formats: &[Format], present_modes: &[wgpu::PresentMode], alpha_modes: &[wgpu::CompositeAlphaMode]| wgpu::SurfaceCapabilities {
            format_capabilities: formats.iter().map(|&format| wgpu::SurfaceFormatCapabilities { format, color_spaces }).collect(),
            present_modes: present_modes.to_vec(),
            alpha_modes: alpha_modes.to_vec(),
            ..Default::default()
        };
        let formats = [Format::Bgra8UnormSrgb, Format::Rgba8UnormSrgb, Format::Rgba16Float, Format::Rgb10a2Unorm, Format::Bgra8Unorm, Format::Rgba8Unorm];
        let modes = [wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo];
        let alphas = [wgpu::CompositeAlphaMode::Opaque, wgpu::CompositeAlphaMode::PreMultiplied];
        let refusal = |spaces, formats: &[Format], modes: &[wgpu::PresentMode], alphas: &[wgpu::CompositeAlphaMode]| platform().surface_refusal(&caps(spaces, formats, modes, alphas));
        let mesa = Spaces::SRGB | Spaces::DISPLAY_P3 | Spaces::BT2100_PQ | Spaces::PASS_THROUGH;
        assert_eq!(refusal(mesa, &formats, &modes, &alphas), None);
        assert_eq!(refusal(Spaces::SRGB, &formats, &modes, &alphas), None);
        assert_eq!(refusal(mesa, &[Format::Rgba16Float, Format::Rgb10a2Unorm], &modes, &alphas).as_deref(), Some(layer_canvas_host::platform::EIGHT_BIT_SURFACE));
        assert!(refusal(Spaces::SRGB, &formats, &[wgpu::PresentMode::Fifo], &alphas).is_some_and(|cause| cause.contains("mailbox")));
        assert!(refusal(Spaces::SRGB, &formats, &modes, &[wgpu::CompositeAlphaMode::Opaque]).is_some_and(|cause| cause.contains("premultiplied")));
    }
}
