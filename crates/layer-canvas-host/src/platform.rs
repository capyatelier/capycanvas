#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InkPresentation {
    Retained,
    RetainedOnArrival,
    FrontBuffer,
}

pub const EIGHT_BIT_SURFACE: &str = "The canvas requires an 8-bit swapchain format";

#[derive(Clone, Copy)]
pub struct CanvasPlatform {
    pub instance_descriptor: fn() -> wgpu::InstanceDescriptor,
    pub hdr_color_space: (wgpu::SurfaceColorSpaces, wgpu::SurfaceColorSpace),
    pub presentation_refusal: fn(&wgpu::SurfaceCapabilities) -> Option<String>,
    pub configure_surface: fn(&mut wgpu::SurfaceConfiguration, &wgpu::SurfaceCapabilities),
    pub swap_chain_addresses: fn(&wgpu::Surface<'_>) -> Vec<String>,
    pub monotonic_ns: fn() -> u64,
    pub thread_cpu_ms: Option<fn() -> f64>,
    pub frames_in_flight: usize,
    pub release_after_gpu: bool,
    pub ink: InkPresentation,
}

impl CanvasPlatform {
    pub fn create_instance(self) -> wgpu::Instance {
        let mut descriptor = (self.instance_descriptor)();
        descriptor.flags = descriptor.flags.with_env();
        layer_host::gpu::process_instance(descriptor)
    }

    pub fn surface_refusal(self, caps: &wgpu::SurfaceCapabilities) -> Option<String> {
        if crate::display_color::ViewColor::sdr_surface(caps, false).is_none() {
            Some(EIGHT_BIT_SURFACE.into())
        } else {
            (self.presentation_refusal)(caps)
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test() -> Self {
        Self {
            instance_descriptor: || {
                let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
                descriptor.backends = wgpu::Backends::PRIMARY;
                descriptor
            },
            hdr_color_space: (wgpu::SurfaceColorSpaces::PASS_THROUGH, wgpu::SurfaceColorSpace::PassThrough),
            presentation_refusal: |_| None,
            configure_surface: |_, _| {},
            swap_chain_addresses: |_| Vec::new(),
            monotonic_ns: test_now_ns,
            thread_cpu_ms: Some(|| 0.),
            frames_in_flight: 2,
            release_after_gpu: false,
            ink: InkPresentation::Retained,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_now_ns() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}
