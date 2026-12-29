#[cfg(not(target_arch = "wasm32"))]
use layer_render::{GpuMemory, GpuMemoryKind};
#[cfg(target_os = "windows")]
use windows::{core::Owned, Win32::{Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    Graphics::Dxgi::{CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, IDXGIAdapter3, IDXGIFactory4},
    System::Threading::{CreateEventW, INFINITE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEDEFAULT}}};

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn usage(device: &wgpu::Device) -> Option<GpuMemory> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    { vulkan_memory(device).map(VulkanHeap::usage) }
    #[cfg(target_os = "windows")]
    { dx12_memory(device).or_else(|| vulkan_memory(device).map(VulkanHeap::usage)) }
    #[cfg(target_vendor = "apple")]
    { metal_memory(device) }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "windows", target_vendor = "apple")))]
    { let _ = device; None }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn facts(device: &wgpu::Device, usage: Option<GpuMemory>) -> layer_core::DeviceMemoryFacts {
    let mut facts = layer_core::DeviceMemoryFacts { budget_bytes: usage.and_then(|sample| sample.budget),
        usage_bytes: usage.map(|sample| sample.bytes), ..Default::default() };
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    if let Some((heap, unified)) = vulkan_topology(device) {
        facts.heap_bytes = heap;
        facts.unified = unified;
    }
    #[cfg(target_os = "windows")]
    if let Some((heap, unified)) = dx12_topology(device) {
        facts.heap_bytes = heap;
        facts.unified = unified;
    }
    #[cfg(target_vendor = "apple")]
    if let Some(metal) = unsafe { device.as_hal::<wgpu::hal::api::Metal>() } {
        use objc2_metal::MTLDevice;
        facts.unified = cfg!(target_abi = "sim") || metal.raw_device().hasUnifiedMemory();
    }
    let _ = device;
    facts
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn vulkan_topology(device: &wgpu::Device) -> Option<(Option<u64>, bool)> {
    use ash::vk;
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let instance = hal.shared_instance().raw_instance();
    let (properties, memory) = unsafe { (instance.get_physical_device_properties(hal.raw_physical_device()),
        instance.get_physical_device_memory_properties(hal.raw_physical_device())) };
    let unified = properties.device_type == vk::PhysicalDeviceType::INTEGRATED_GPU
        && memory.memory_types[..memory.memory_type_count as usize].iter().any(|kind|
            kind.property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE));
    Some((largest_local_heap(&memory), unified))
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn largest_local_heap(memory: &ash::vk::PhysicalDeviceMemoryProperties) -> Option<u64> {
    memory.memory_heaps[..memory.memory_heap_count as usize].iter()
        .filter(|heap| heap.flags.contains(ash::vk::MemoryHeapFlags::DEVICE_LOCAL)).map(|heap| heap.size).max()
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
pub(super) fn card_bytes(adapter: &wgpu::Adapter) -> Option<u64> {
    if adapter.get_info().device_type != wgpu::DeviceType::DiscreteGpu { return None; }
    #[cfg(target_os = "windows")]
    if let Some(hal) = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() } {
        return unsafe { hal.raw_adapter().GetDesc1() }.ok().map(|card| card.DedicatedVideoMemory as u64).filter(|bytes| *bytes != 0);
    }
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
    largest_local_heap(&unsafe { hal.shared_instance().raw_instance().get_physical_device_memory_properties(hal.raw_physical_device()) })
}

#[cfg(target_os = "windows")]
fn dx12_topology(device: &wgpu::Device) -> Option<(Option<u64>, bool)> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_ARCHITECTURE1, D3D12_FEATURE_DATA_ARCHITECTURE1};
    let adapter = dx12_adapter(device)?;
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    let description = unsafe { adapter.GetDesc1() }.ok()?;
    let mut architecture = D3D12_FEATURE_DATA_ARCHITECTURE1::default();
    let unified = unsafe { hal.raw_device().CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE1,
        (&raw mut architecture).cast(), std::mem::size_of_val(&architecture) as u32) }.ok().map(|()| architecture.UMA.as_bool())?;
    Some(((description.DedicatedVideoMemory != 0).then_some(description.DedicatedVideoMemory as u64), unified))
}

#[cfg(target_vendor = "apple")]
fn metal_memory(device: &wgpu::Device) -> Option<GpuMemory> {
    // SAFETY: the guard retains wgpu's live device. These read-only Metal
    // properties neither allocate resources nor submit work.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
    use objc2_metal::MTLDevice;
    let metal = hal.raw_device();
    Some(GpuMemory { kind: GpuMemoryKind::MetalAllocated, bytes: metal.currentAllocatedSize() as u64,
        budget: std::num::NonZeroU64::new(metal.recommendedMaxWorkingSetSize()).map(std::num::NonZeroU64::get) })
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
#[derive(Clone, Copy)]
struct VulkanHeap { bytes: u64, budget: u64, size: u64 }

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
impl VulkanHeap {
    fn available(&self) -> u64 { self.budget.min(self.size).saturating_sub(self.bytes) }
    fn usage(self) -> GpuMemory { GpuMemory { kind: GpuMemoryKind::VulkanHeap, bytes: self.bytes, budget: Some(self.budget) } }
    fn select(heaps: impl Iterator<Item = Self>) -> Option<Self> { heaps.max_by_key(Self::available) }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn vulkan_memory(device: &wgpu::Device) -> Option<VulkanHeap> {
    use ash::vk;
    // SAFETY: the guard keeps wgpu's device/instance alive. We only query
    // immutable physical-device properties and never mutate/destroy its objects.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    if !hal
        .enabled_device_extensions()
        .contains(&ash::ext::memory_budget::NAME)
        || hal.shared_instance().instance_api_version() < vk::API_VERSION_1_1
    {
        return None;
    }
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
    // SAFETY: Vulkan 1.1 and VK_EXT_memory_budget are present. Both output
    // structures live through the call and the physical device belongs to this
    // live instance. The query does not submit work or change allocator state.
    unsafe {
        hal.shared_instance()
            .raw_instance()
            .get_physical_device_memory_properties2(hal.raw_physical_device(), &mut properties);
    }
    let memory = properties.memory_properties;
    // Do not sum unrelated heaps: a texture must fit one device-local heap.
    VulkanHeap::select(memory.memory_heaps[..memory.memory_heap_count as usize]
        .iter()
        .enumerate()
        .filter(|(_, heap)| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
        .map(|(i, heap)| VulkanHeap { bytes: budget.heap_usage[i], budget: budget.heap_budget[i], size: heap.size }))
}

#[cfg(target_os = "windows")]
fn dx12_adapter(device: &wgpu::Device) -> Option<IDXGIAdapter3> {
    // The guard retains the renderer's live device. Query the matching adapter,
    // not an arbitrary monitor or the amount of installed/shared video memory.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.ok()?;
    unsafe { factory.EnumAdapterByLuid(hal.raw_device().GetAdapterLuid()) }.ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn removed_reason(device: &wgpu::Device) -> Option<String> {
    #[cfg(target_os = "windows")]
    return unsafe { device.as_hal::<wgpu::hal::api::Dx12>()?.raw_device().GetDeviceRemovedReason() }.err()
        .map(|error| format!("{:#010x}", error.code().0));
    #[cfg(not(target_os = "windows"))]
    { let _ = device; None }
}

#[cfg(target_os = "windows")]
fn dx12_memory(device: &wgpu::Device) -> Option<GpuMemory> {
    let adapter = dx12_adapter(device)?;
    let mut memory = Default::default();
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory) }.ok()?;
    Some(GpuMemory { kind: GpuMemoryKind::DxgiLocal, bytes: memory.CurrentUsage, budget: Some(memory.Budget) })
}

#[cfg(target_os = "windows")]
pub(super) struct BudgetWatch {
    adapter: IDXGIAdapter3,
    cookie: u32,
    wait: HANDLE,
    kept: Option<(Owned<HANDLE>, Box<Box<dyn Fn() + Send + Sync>>)>,
}

#[cfg(target_os = "windows")]
impl BudgetWatch {
    pub(super) fn new(device: &wgpu::Device, changed: Box<dyn Fn() + Send + Sync>) -> Option<Self> {
        let adapter = dx12_adapter(device)?;
        let changed = Box::new(changed);
        let event = unsafe { Owned::new(CreateEventW(None, false, false, None).ok()?) };
        let cookie = unsafe { adapter.RegisterVideoMemoryBudgetChangeNotificationEvent(*event) }.ok()?;
        let context = (&raw const *changed).cast();
        let mut watch = Self { adapter, cookie, wait: HANDLE::default(), kept: None };
        let signal = *event;
        watch.kept = Some((event, changed));
        unsafe { RegisterWaitForSingleObject(&mut watch.wait, signal, Some(budget_changed), Some(context), INFINITE, WT_EXECUTEDEFAULT) }.ok()?;
        Some(watch)
    }
}

#[cfg(target_os = "windows")]
impl Drop for BudgetWatch {
    fn drop(&mut self) {
        unsafe {
            self.adapter.UnregisterVideoMemoryBudgetChangeNotification(self.cookie);
            if !self.wait.is_invalid() && UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE)).is_err() { std::mem::forget(self.kept.take()); }
        }
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn budget_changed(context: *mut std::ffi::c_void, _timed_out: bool) {
    // SAFETY: `UnregisterWaitEx` ends every callback before the watch frees its context.
    unsafe { (*context.cast::<Box<dyn Fn() + Send + Sync>>())() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_os = "windows")]
    fn a_budget_watch_reports_its_event_until_it_is_dropped() {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        let adapter = pollster::block_on(wgpu::Instance::new(descriptor).request_adapter(&Default::default())).unwrap();
        let (device, _queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let (changed, reports) = std::sync::mpsc::channel();
        let watch = BudgetWatch::new(&device, Box::new(move || { let _ = changed.send(()); })).expect("Direct3D 12 announces budget changes");
        unsafe { windows::Win32::System::Threading::SetEvent(*watch.kept.as_ref().unwrap().0) }.unwrap();
        reports.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        drop(watch);
        while reports.try_recv().is_ok() {}
        assert_eq!(reports.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected), "a dropped watch keeps its callback alive");
    }
    #[test]
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    fn vulkan_usage_preserves_raw_values_while_heap_selection_clamps_size() {
        let heap = VulkanHeap { bytes: 1024, budget: 8192, size: 4096 };
        assert_eq!(heap.available(), 3072);
        assert_eq!(heap.usage(), GpuMemory { kind: GpuMemoryKind::VulkanHeap, bytes: 1024, budget: Some(8192) });
        let over = VulkanHeap { bytes: 8192, ..heap };
        assert_eq!(over.available(), 0);
        assert_eq!(over.usage().bytes, 8192);
    }
    #[test]
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    fn vulkan_usage_selects_the_local_heap_with_most_available_bytes() {
        let heaps = [VulkanHeap { bytes: 0, budget: 8192, size: 4 }, VulkanHeap { bytes: 1, budget: 8, size: 8 }];
        let selected = VulkanHeap::select(heaps.into_iter()).unwrap();
        assert_eq!(selected.available(), 7);
        assert_eq!(selected.usage(), GpuMemory { kind: GpuMemoryKind::VulkanHeap, bytes: 1, budget: Some(8) });
        assert!(VulkanHeap::select(std::iter::empty()).is_none());
    }
}
