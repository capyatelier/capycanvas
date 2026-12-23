fn main() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    for (index, adapter) in pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY)).iter().enumerate() {
        println!("LAYER_GPU_INDEX={index}: {:?}", adapter.get_info());
    }
}
