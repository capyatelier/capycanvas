use ctk_runtime::platform::{GpuBackendFactory, GpuContext};

pub struct WebGpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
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
        Ok(Self { instance, adapter, device, queue })
    }

    fn context(&self) -> GpuContext {
        GpuContext { adapter: self.adapter.clone(), device: self.device.clone(), queue: self.queue.clone() }
    }
}

impl GpuBackendFactory for WebGpu {
    fn create_instance(&self) -> wgpu::Instance {
        self.instance.clone()
    }

    fn create_headless(&self, _instance: &wgpu::Instance) -> Result<GpuContext, String> {
        Ok(self.context())
    }

    fn create_for_surface(&self, _instance: &wgpu::Instance, _surface: &wgpu::Surface<'static>) -> Result<GpuContext, String> {
        Ok(self.context())
    }
}
