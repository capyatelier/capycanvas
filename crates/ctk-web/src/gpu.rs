use ctk_runtime::platform::GpuBackendFactory;

pub struct WebGpu {
    instance: wgpu::Instance,
    _adapter: wgpu::Adapter,
    _device: wgpu::Device,
    _queue: wgpu::Queue,
}

impl WebGpu {
    pub async fn request(limits: impl FnOnce(&wgpu::Adapter) -> wgpu::DeviceDescriptor<'static>) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = match instance.request_adapter(&options).await {
            Ok(adapter) => adapter,
            Err(_) => instance.request_adapter(&options).await.map_err(|error| format!("WebGPU adapter: {error}"))?,
        };
        let (device, queue) = adapter.request_device(&limits(&adapter)).await.map_err(|error| format!("WebGPU device: {error}"))?;
        Ok(Self { instance, _adapter: adapter, _device: device, _queue: queue })
    }
}

impl GpuBackendFactory for WebGpu {
    fn create_instance(&self) -> wgpu::Instance {
        self.instance.clone()
    }
}
