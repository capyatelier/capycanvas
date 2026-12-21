//! Bindings live with the resources that bound their lifetime. Replacing a
//! dependent buffer/view replaces a retained binding, rather than growing
//! a global cache that can keep retired tiles or stroke state alive.
use std::sync::{Arc, Mutex, Weak};

type BindingEntry<K> = Option<Box<(K, wgpu::BindGroup)>>;
type MaterialHolderKey = (Option<layer_core::SourceTarget>, [u32; 2]);

pub(super) struct CachedBinding<K, const N: usize = 1>(Mutex<[BindingEntry<K>; N]>);
impl<K, const N: usize> Default for CachedBinding<K, N> {
    fn default() -> Self {
        Self(Mutex::new(std::array::from_fn(|_| None)))
    }
}
impl<K, const N: usize> CachedBinding<K, N> {
    pub fn clear(&self) {
        *self.0.lock().unwrap() = std::array::from_fn(|_| None);
    }
    pub fn forget(&self, binds: impl Fn(&K) -> bool) {
        for entry in self.0.lock().unwrap().iter_mut().filter(|entry| entry.as_deref().is_some_and(|(key, _)| binds(key))) {
            *entry = None;
        }
    }
}
impl<K: PartialEq, const N: usize> CachedBinding<K, N> {
    pub fn get(&self, key: K, create: impl FnOnce(&K) -> wgpu::BindGroup) -> wgpu::BindGroup {
        let mut entries = self.0.lock().unwrap();
        let found = entries.iter().position(|entry| entry.as_deref().is_some_and(|(previous, _)| *previous == key));
        let slot = found.or_else(|| entries.iter().position(Option::is_none)).unwrap_or(N - 1);
        entries[..=slot].rotate_right(1);
        if found.is_none() {
            let binding = create(&key);
            entries[0] = Some(Box::new((key, binding)));
        }
        entries[0].as_deref().unwrap().1.clone()
    }
}

/// A material job's inputs: the buffers, then the nine neighborhood slots,
/// stroke coverage and starting paint it binds.
pub(super) type MaterialKey = ([wgpu::Buffer; 2], [wgpu::TextureView; 11]);
pub(super) type MaterialOutput =
    CachedBinding<(wgpu::Buffer, wgpu::TextureView, Option<wgpu::TextureView>, Option<wgpu::Buffer>)>;

pub(super) struct MaterialSources {
    pub key: MaterialKey,
    pub display: Option<MaterialKey>,
    pub page_local: bool,
    pub complete: bool,
}

#[derive(Default)]
pub(super) struct MaterialBindings {
    pub input: CachedBinding<MaterialKey, 2>,
    pub display: CachedBinding<MaterialKey>,
    pub gather: CachedBinding<(wgpu::Buffer, [wgpu::TextureView; 3])>,
    pub output: MaterialOutput,
}
impl MaterialBindings {
    pub fn inputs(&self, sources: MaterialSources, create: impl Fn(&MaterialKey) -> wgpu::BindGroup) -> (wgpu::BindGroup, Option<wgpu::BindGroup>) {
        if !sources.page_local {
            return (create(&sources.key), sources.display.as_ref().map(&create));
        }
        (self.input.get(sources.key, &create), sources.display.map(|key| self.display.get(key, &create)))
    }
    pub fn clear(&self) {
        self.input.clear();
        self.display.clear();
        self.gather.clear();
        self.output.clear();
    }
    pub fn forget(&self, views: &[wgpu::TextureView], buffers: &[wgpu::Buffer]) {
        let (view, buffer) = (|view: &wgpu::TextureView| views.contains(view), |buffer: &wgpu::Buffer| buffers.contains(buffer));
        let material = |(bound, sampled): &MaterialKey| bound.iter().any(buffer) || sampled.iter().any(view);
        self.input.forget(material);
        self.display.forget(material);
        self.gather.forget(|(style, written)| buffer(style) || written.iter().any(view));
        self.output.forget(|(style, color, state, changed)| buffer(style) || view(color) || state.as_ref().is_some_and(view) || changed.as_ref().is_some_and(buffer));
    }
}

#[derive(Default)]
pub(super) struct MaterialHolders(std::collections::HashMap<MaterialHolderKey, Vec<Weak<MaterialBindings>>>);
impl MaterialHolders {
    pub fn hold(&mut self, target: Option<layer_core::SourceTarget>, coordinate: [u32; 2], bindings: &Arc<MaterialBindings>) {
        let holders = self.0.entry((target, coordinate)).or_default();
        holders.retain(|holder| holder.strong_count() != 0);
        if !holders.iter().any(|holder| holder.as_ptr() == Arc::as_ptr(bindings)) {
            holders.push(Arc::downgrade(bindings));
        }
    }
    pub fn forget(&self, target: Option<layer_core::SourceTarget>, coordinate: [u32; 2], views: &[wgpu::TextureView], buffers: &[wgpu::Buffer]) {
        if self.0.is_empty() {
            return;
        }
        let locations = [(target, coordinate), (None, coordinate)];
        for holder in locations[..if target.is_some() { 2 } else { 1 }].iter().filter_map(|at| self.0.get(at)).flatten().filter_map(Weak::upgrade) {
            #[cfg(test)] crate::test_support::PassCounts {binding_visits: 1, ..Default::default()}.record();
            holder.forget(views, buffers);
        }
    }
    pub fn release_prediction(&mut self) {
        self.0.retain(|(target, _), holders| {
            holders.retain(|holder| holder.strong_count() != 0);
            target.is_some() && !holders.is_empty()
        });
    }
}

pub(super) fn texture(binding: u32, visibility: wgpu::ShaderStages, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    texture_of(binding, visibility, wgpu::TextureSampleType::Float { filterable }, wgpu::TextureViewDimension::D2)
}
pub(super) fn texture_array(binding: u32, visibility: wgpu::ShaderStages, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    texture_of(binding, visibility, wgpu::TextureSampleType::Float { filterable }, wgpu::TextureViewDimension::D2Array)
}
pub(super) fn float_texture(binding: u32, visibility: wgpu::ShaderStages, device: &super::PipelineDevice) -> wgpu::BindGroupLayoutEntry {
    texture(binding, visibility, device.float32_filterable())
}
pub(super) fn texture_of(
    binding: u32,
    visibility: wgpu::ShaderStages,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    let ty = wgpu::BindingType::Texture { sample_type, view_dimension, multisampled: false };
    wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
}
pub(super) fn storage_texture(
    binding: u32,
    visibility: wgpu::ShaderStages,
    format: wgpu::TextureFormat,
    access: wgpu::StorageTextureAccess,
) -> wgpu::BindGroupLayoutEntry {
    let ty = wgpu::BindingType::StorageTexture { access, format, view_dimension: wgpu::TextureViewDimension::D2 };
    wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
}
pub(super) fn buffer(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BufferBindingType,
    has_dynamic_offset: bool,
    min_binding_size: Option<wgpu::BufferSize>,
) -> wgpu::BindGroupLayoutEntry {
    let ty = wgpu::BindingType::Buffer { ty, has_dynamic_offset, min_binding_size };
    wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
}
pub(super) fn sampler(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Sampler(ty), count: None }
}
#[derive(Clone)]
pub(crate) struct Layout {
    raw: wgpu::BindGroupLayout,
    slots: Box<[u32]>,
}

impl std::ops::Deref for Layout {
    type Target = wgpu::BindGroupLayout;

    fn deref(&self) -> &Self::Target {
        &self.raw
    }
}

fn layout_slots(label: &str, entries: &[wgpu::BindGroupLayoutEntry]) -> Box<[u32]> {
    let mut slots: Vec<u32> = entries.iter().map(|entry| entry.binding).collect();
    slots.sort_unstable();
    assert!(
        slots.windows(2).all(|pair| pair[0] != pair[1]),
        "bind group layout '{label}' contains duplicate binding numbers: {slots:?}"
    );
    slots.into_boxed_slice()
}

fn map_binding_slots<T>(label: &str, slots: &[u32], items: impl IntoIterator<Item = T>) -> Vec<(u32, T)> {
    let mut iter = items.into_iter();
    let mut mapped = Vec::with_capacity(slots.len());
    for &binding in slots {
        let item = iter.next().unwrap_or_else(|| {
            panic!(
                "bind group '{label}' received {} resource(s) for layout with {} slot(s) ({slots:?})",
                mapped.len(),
                slots.len()
            )
        });
        mapped.push((binding, item));
    }
    assert!(
        iter.next().is_none(),
        "bind group '{label}' received more resources than layout's {} slot(s) ({slots:?})",
        slots.len()
    );
    mapped
}

pub(crate) fn layout(device: &wgpu::Device, label: &str, entries: &[wgpu::BindGroupLayoutEntry]) -> Layout {
    let slots = layout_slots(label, entries);
    let raw = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
    Layout { raw, slots }
}

pub(crate) fn group<'a>(
    device: &wgpu::Device,
    label: &str,
    layout: &Layout,
    resources: impl IntoIterator<Item = wgpu::BindingResource<'a>>,
) -> wgpu::BindGroup {
    let entries: Vec<_> = map_binding_slots(label, &layout.slots, resources)
        .into_iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
        .collect();
    #[cfg(test)] crate::scene::sources::gpu_object_created();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout: &layout.raw, entries: &entries })
}

#[cfg(test)]
mod tests {
    use super::{layout_slots, map_binding_slots, sampler};

    fn dummy_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        sampler(binding, wgpu::ShaderStages::FRAGMENT, wgpu::SamplerBindingType::Filtering)
    }

    #[test]
    fn sparse_slots_map_resources_to_declared_binding_numbers() {
        let entries = [dummy_entry(0), dummy_entry(1), dummy_entry(3), dummy_entry(4)];
        let slots = layout_slots("backdrop rail glass", &entries);
        assert_eq!(&*slots, &[0, 1, 3, 4]);
        let mapped = map_binding_slots("backdrop rail glass", &slots, ["blur", "samp", "sharp", "u"]);
        assert_eq!(mapped, vec![(0, "blur"), (1, "samp"), (3, "sharp"), (4, "u")]);
    }

    #[test]
    fn unsorted_layout_entries_normalize_to_ascending_binding_slots() {
        let entries = [dummy_entry(10), dummy_entry(0), dummy_entry(4), dummy_entry(1)];
        let slots = layout_slots("unsorted", &entries);
        assert_eq!(&*slots, &[0, 1, 4, 10]);
        let mapped = map_binding_slots("unsorted", &slots, ["b0", "b1", "b4", "b10"]);
        assert_eq!(mapped, vec![(0, "b0"), (1, "b1"), (4, "b4"), (10, "b10")]);
    }

    #[test]
    #[should_panic(expected = "duplicate binding numbers")]
    fn duplicate_layout_binding_numbers_panic() {
        let entries = [dummy_entry(0), dummy_entry(3), dummy_entry(3)];
        let _ = layout_slots("dup", &entries);
    }

    #[test]
    #[should_panic(expected = "received 3 resource(s) for layout with 4 slot(s)")]
    fn too_few_resources_panic() {
        let _ = map_binding_slots("short", &[0, 1, 3, 4], ["a", "b", "c"]);
    }

    #[test]
    #[should_panic(expected = "received more resources than layout's 2 slot(s)")]
    fn too_many_resources_panic() {
        let _ = map_binding_slots("long", &[0, 2], ["a", "b", "c"]);
    }
}
