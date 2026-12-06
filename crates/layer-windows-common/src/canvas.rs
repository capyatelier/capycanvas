use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};

pub fn platform(qpc_now_ns: fn() -> u64, thread_cpu_ms: fn() -> f64) -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor,
        hdr_color_space: (
            wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
            wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
        ),
        presentation_refusal,
        configure_surface,
        swap_chain_addresses: dx12_swap_chain_addresses,
        monotonic_ns: qpc_now_ns,
        thread_cpu_ms,
        frames_in_flight: 1,
        release_after_gpu: true,
        ink: InkPresentation::Retained,
    }
}

fn instance_descriptor() -> wgpu::InstanceDescriptor {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.backend_options.dx12.shader_compiler =
        wgpu::Dx12Compiler::from_env().unwrap_or_else(bundled_dx12_shader_compiler);
    descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
    descriptor
}

fn bundled_dx12_shader_compiler() -> wgpu::Dx12Compiler {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("dxcompiler.dll"))
        .filter(|path| path.is_file())
        .and_then(|path| path.to_str().map(str::to_owned))
        .map_or(wgpu::Dx12Compiler::Fxc, |dxc_path| {
            wgpu::Dx12Compiler::DynamicDxc { dxc_path }
        })
}

fn dx12_swap_chain_addresses(surface: &wgpu::Surface<'_>) -> Vec<String> {
    use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
    use windows::core::Interface;
    let Some(native) = (unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return Vec::new();
    };
    let Some(swapchain) = native.swap_chain() else {
        return Vec::new();
    };
    let Ok(base) = swapchain.cast::<IDXGISwapChain>() else {
        return vec![format!("{:#x}", swapchain.as_raw() as usize)];
    };
    vec![
        format!("{:#x}", base.as_raw() as usize),
        format!("{:#x}", swapchain.as_raw() as usize),
    ]
}

fn configure_surface(config: &mut wgpu::SurfaceConfiguration, caps: &wgpu::SurfaceCapabilities) {
    config.alpha_mode = if caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::Opaque)
    {
        wgpu::CompositeAlphaMode::Opaque
    } else {
        wgpu::CompositeAlphaMode::PreMultiplied
    };
    config.present_mode = if caps
        .present_modes
        .contains(&wgpu::PresentMode::Immediate)
    {
        wgpu::PresentMode::Immediate
    } else if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
        wgpu::PresentMode::Mailbox
    } else {
        wgpu::PresentMode::Fifo
    };
}

fn presentation_refusal(caps: &wgpu::SurfaceCapabilities) -> Option<String> {
    if !caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque)
        && !caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied)
    {
        Some("Windows swapchain requires opaque or premultiplied alpha".into())
    } else if !caps.present_modes.contains(&wgpu::PresentMode::Immediate)
        && !caps.present_modes.contains(&wgpu::PresentMode::Mailbox)
        && !caps.present_modes.contains(&wgpu::PresentMode::Fifo)
    {
        Some("Windows swapchain requires immediate, mailbox, or fifo presentation".into())
    } else {
        None
    }
}
