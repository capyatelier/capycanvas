//! Vulkan Surface and Swapchain implementation using native Vulkan surfaces.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::any::Any;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ash::{khr, vk};
use parking_lot::{Mutex, MutexGuard};

use crate::vulkan::{
    conv, map_host_device_oom_and_lost_err,
    semaphore_list::SemaphoreType,
    swapchain::{
        Surface, SurfaceTextureMetadata, Swapchain, SwapchainSubmissionSemaphoreGuard, WindowHandle,
    },
    DeviceShared, InstanceShared,
};

#[cfg(test)]
mod tests;

fn images_kept_by_presentation(caps: &vk::SurfaceCapabilitiesKHR) -> u32 {
    caps.min_image_count - 1
}

fn max_image_count(caps: &vk::SurfaceCapabilitiesKHR) -> u32 {
    if caps.max_image_count == 0 { !0 } else { caps.max_image_count }
}

fn frame_latencies(caps: &vk::SurfaceCapabilitiesKHR) -> core::ops::RangeInclusive<u32> {
    1..=max_image_count(caps) - images_kept_by_presentation(caps)
}

fn swapchain_image_count(frame_latency: u32, caps: &vk::SurfaceCapabilitiesKHR) -> u32 {
    frame_latency.saturating_add(images_kept_by_presentation(caps)).min(max_image_count(caps))
}

pub(crate) struct NativeSurface {
    raw: vk::SurfaceKHR,
    functor: khr::surface::Instance,
    instance: Arc<InstanceShared>,
    pre_transform: AtomicU32,
    retain_contents: AtomicBool,
    use_present_queue: AtomicBool,
    #[cfg(windows)]
    hdr_source: Option<crate::auxil::dxgi::hdr::DxgiHdrSource>,
}

impl NativeSurface {
    pub fn from_vk_surface_khr(
        instance: &crate::vulkan::Instance,
        raw: vk::SurfaceKHR,
        hwnd: Option<WindowHandle>,
    ) -> Self {
        #[cfg(not(windows))]
        let _ = hwnd;
        let functor = khr::surface::Instance::new(&instance.shared.entry, &instance.shared.raw);
        Self {
            raw,
            functor,
            instance: Arc::clone(&instance.shared),
            pre_transform: AtomicU32::new(vk::SurfaceTransformFlagsKHR::IDENTITY.as_raw()),
            retain_contents: AtomicBool::new(false),
            use_present_queue: AtomicBool::new(false),
            #[cfg(windows)]
            hdr_source: hwnd.map(|wh| crate::auxil::dxgi::hdr::DxgiHdrSource::new(wh.0)),
        }
    }

    pub fn set_retain_contents(&self, retain: bool) {
        self.retain_contents.store(retain, Ordering::Release);
    }

    pub fn set_use_present_queue(&self, dedicated: bool) {
        self.use_present_queue.store(dedicated, Ordering::Release);
    }

    pub fn as_raw(&self) -> vk::SurfaceKHR {
        self.raw
    }

    pub fn pre_rotate(&self, adapter: &crate::vulkan::Adapter) -> Result<u32, vk::Result> {
        let caps = unsafe {
            self.functor.get_physical_device_surface_capabilities(adapter.raw, self.raw)?
        };
        let turns = match caps.current_transform {
            vk::SurfaceTransformFlagsKHR::ROTATE_90 => 1,
            vk::SurfaceTransformFlagsKHR::ROTATE_180 => 2,
            vk::SurfaceTransformFlagsKHR::ROTATE_270 => 3,
            _ => 0,
        };
        self.set_pre_rotation(turns);
        Ok(turns)
    }

    pub fn set_pre_rotation(&self, clockwise_quarter_turns: u32) {
        self.pre_transform.store(1 << (clockwise_quarter_turns % 4), Ordering::Relaxed);
    }
}

impl Drop for NativeSurface {
    fn drop(&mut self) {
        unsafe {
            self.functor.destroy_surface(self.raw, None);
        }
    }
}

impl Surface for NativeSurface {
    fn surface_capabilities(
        &self,
        adapter: &crate::vulkan::Adapter,
    ) -> Option<crate::SurfaceCapabilities> {
        if !adapter.private_caps.can_present {
            return None;
        }
        let queue_family_index = 0; //TODO
        {
            profiling::scope!("vkGetPhysicalDeviceSurfaceSupportKHR");
            match unsafe {
                self.functor.get_physical_device_surface_support(
                    adapter.raw,
                    queue_family_index,
                    self.raw,
                )
            } {
                Ok(true) => (),
                Ok(false) => return None,
                Err(e) => {
                    log::error!("get_physical_device_surface_support: {e}");
                    return None;
                }
            }
        }

        let caps = {
            profiling::scope!("vkGetPhysicalDeviceSurfaceCapabilitiesKHR");
            match unsafe {
                self.functor
                    .get_physical_device_surface_capabilities(adapter.raw, self.raw)
            } {
                Ok(caps) => caps,
                Err(e) => {
                    log::error!("get_physical_device_surface_capabilities: {e}");
                    return None;
                }
            }
        };

        // `0xFFFFFFFF` indicates that the extent depends on the created swapchain.
        let current_extent = if caps.current_extent.width != !0 && caps.current_extent.height != !0
        {
            Some(wgt::Extent3d {
                width: caps.current_extent.width,
                height: caps.current_extent.height,
                depth_or_array_layers: 1,
            })
        } else {
            None
        };

        let raw_present_modes = {
            profiling::scope!("vkGetPhysicalDeviceSurfacePresentModesKHR");
            match unsafe {
                self.functor
                    .get_physical_device_surface_present_modes(adapter.raw, self.raw)
            } {
                Ok(present_modes) => present_modes,
                Err(e) => {
                    log::error!("get_physical_device_surface_present_modes: {e}");
                    // Per definition of `SurfaceCapabilities`, there must be at least one present mode.
                    return None;
                }
            }
        };

        let raw_surface_formats = {
            profiling::scope!("vkGetPhysicalDeviceSurfaceFormatsKHR");
            match unsafe {
                self.functor
                    .get_physical_device_surface_formats(adapter.raw, self.raw)
            } {
                Ok(formats) => formats,
                Err(e) => {
                    log::error!("get_physical_device_surface_formats: {e}");
                    // Per definition of `SurfaceCapabilities`, there must be at least one present format.
                    return None;
                }
            }
        };

        // Group the driver's (format, color space) pairs into one entry per
        // format, preserving the driver's format order.
        let mut formats: Vec<wgt::SurfaceFormatCapabilities> = Vec::new();
        for (format, color_space) in raw_surface_formats
            .into_iter()
            .filter_map(conv::map_vk_surface_formats)
        {
            let color_spaces = color_space.to_color_spaces().unwrap();
            match formats.iter_mut().find(|fc| fc.format == format) {
                Some(fc) => fc.color_spaces |= color_spaces,
                None => formats.push(wgt::SurfaceFormatCapabilities {
                    format,
                    color_spaces,
                }),
            }
        }
        let shared_usage = if adapter.supports_retained_presentation() {
            let loader = khr::get_surface_capabilities2::Instance::new(&self.instance.entry, &self.instance.raw);
            let mut shared = vk::SharedPresentSurfaceCapabilitiesKHR::default();
            let mut caps = vk::SurfaceCapabilities2KHR::default().push_next(&mut shared);
            unsafe { loader.get_physical_device_surface_capabilities2(adapter.raw, &vk::PhysicalDeviceSurfaceInfo2KHR::default().surface(self.raw), &mut caps) }
                .ok().map(|()| shared.shared_present_supported_usage_flags)
        } else { None };
        Some(crate::SurfaceCapabilities {
            formats,
            maximum_frame_latency: frame_latencies(&caps),
            current_extent,
            usage: conv::map_vk_image_usage(caps.supported_usage_flags),
            present_modes: raw_present_modes
                .into_iter()
                .filter(|mode| *mode != vk::PresentModeKHR::SHARED_DEMAND_REFRESH ||
                    shared_usage.is_some_and(|u| u.contains(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST)))
                .flat_map(conv::map_vk_present_mode)
                .collect(),
            composite_alpha_modes: conv::map_vk_composite_alpha(caps.supported_composite_alpha),
        })
    }

    unsafe fn create_swapchain(
        &self,
        device: &crate::vulkan::Device,
        config: &crate::SurfaceConfiguration,
        provided_old_swapchain: Option<Box<dyn Swapchain>>,
    ) -> Result<Box<dyn Swapchain>, crate::SurfaceError> {
        profiling::scope!("Device::create_swapchain");
        let functor = khr::swapchain::Device::new(&self.instance.raw, &device.shared.raw);

        let old_swapchain = provided_old_swapchain
            .as_ref()
            .map(|osc| osc.as_any().downcast_ref::<NativeSwapchain>().unwrap().raw)
            .unwrap_or(vk::SwapchainKHR::null());

        let color_space = conv::map_surface_color_space(config.color_space);

        let original_format = device.shared.private_caps.map_texture_format(config.format);
        let mut raw_flags = vk::SwapchainCreateFlagsKHR::empty();
        let mut raw_view_formats: Vec<vk::Format> = vec![];
        if !config.view_formats.is_empty() {
            raw_flags |= vk::SwapchainCreateFlagsKHR::MUTABLE_FORMAT;
            raw_view_formats = config
                .view_formats
                .iter()
                .map(|f| device.shared.private_caps.map_texture_format(*f))
                .collect();
            raw_view_formats.push(original_format);
        }

        let shared = config.present_mode == wgt::PresentMode::SharedDemandRefresh;
        let image_count = if shared {
            1
        } else {
            let caps = unsafe { self.functor.get_physical_device_surface_capabilities(device.shared.physical_device, self.raw) }
                .map_err(|error| match error {
                    vk::Result::ERROR_SURFACE_LOST_KHR => crate::SurfaceError::Lost,
                    other => map_host_device_oom_and_lost_err(other).into(),
                })?;
            swapchain_image_count(config.maximum_frame_latency, &caps)
        };
        if shared {
            if !device.shared.enabled_extensions.contains(&ash::ext::swapchain_maintenance1::NAME) {
                return Err(crate::SurfaceError::Other("Shared presentation requires present fences"));
            }
            let loader = khr::get_surface_capabilities2::Instance::new(&self.instance.entry, &self.instance.raw);
            let mut shared_caps = vk::SharedPresentSurfaceCapabilitiesKHR::default();
            let mut caps = vk::SurfaceCapabilities2KHR::default().push_next(&mut shared_caps);
            unsafe { loader.get_physical_device_surface_capabilities2(device.shared.physical_device, &vk::PhysicalDeviceSurfaceInfo2KHR::default().surface(self.raw), &mut caps) }
                .map_err(map_host_device_oom_and_lost_err)?;
            if !shared_caps.shared_present_supported_usage_flags.contains(conv::map_texture_usage(config.usage)) {
                return Err(crate::SurfaceError::Other("Unsupported shared image usage"));
            }
        }
        let mut info = vk::SwapchainCreateInfoKHR::default()
            .flags(raw_flags)
            .surface(self.raw)
            .min_image_count(image_count)
            .image_format(original_format)
            .image_color_space(color_space)
            .image_extent(vk::Extent2D {
                width: config.extent.width,
                height: config.extent.height,
            })
            .image_array_layers(config.extent.depth_or_array_layers)
            .image_usage(conv::map_texture_usage(config.usage))
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(vk::SurfaceTransformFlagsKHR::from_raw(self.pre_transform.load(Ordering::Relaxed)))
            .composite_alpha(conv::map_composite_alpha_mode(config.composite_alpha_mode))
            .present_mode(conv::map_present_mode(config.present_mode))
            .clipped(true)
            .old_swapchain(old_swapchain);

        let mut format_list_info = vk::ImageFormatListCreateInfo::default();
        if !raw_view_formats.is_empty() {
            format_list_info = format_list_info.view_formats(&raw_view_formats);
            info = info.push_next(&mut format_list_info);
        }

        let result = {
            profiling::scope!("vkCreateSwapchainKHR");
            unsafe { functor.create_swapchain(&info, None) }
        };

        let raw = match result {
            Ok(swapchain) => swapchain,
            Err(error) => {
                return Err(match error {
                    vk::Result::ERROR_SURFACE_LOST_KHR
                    | vk::Result::ERROR_INITIALIZATION_FAILED => crate::SurfaceError::Lost,
                    vk::Result::ERROR_NATIVE_WINDOW_IN_USE_KHR => {
                        crate::SurfaceError::Other("Native window is in use")
                    }
                    // We don't use VK_EXT_image_compression_control
                    // VK_ERROR_COMPRESSION_EXHAUSTED_EXT
                    other => map_host_device_oom_and_lost_err(other).into(),
                });
            }
        };

        // Own the swapchain before any fallible allocations so partial setup
        // releases all fences/semaphores as well as the native swapchain.
        let retain_contents = self.retain_contents.load(Ordering::Acquire);
        let use_present_queue = self.use_present_queue.load(Ordering::Acquire);
        let incremental_present = device
            .shared
            .enabled_extensions
            .contains(&khr::incremental_present::NAME);
        let mut swapchain = Box::new(NativeSwapchain {
            raw, functor, device: Arc::clone(&device.shared), config: config.clone(),
            images: Vec::new(), fence: None, acquire_semaphores: Vec::new(),
            present_semaphores: Vec::new(), next_acquire_index: 0, next_present_time: None,
            shared, shared_acquired: false, present_state: PresentState::default(),
            present_fences: Vec::new(), present_pending: Vec::new(),
            retain_contents, use_present_queue, incremental_present,
            frame_generation: 0, image_last_presented: Vec::new(),
        });
        let setup = (|| -> Result<(), crate::SurfaceError> {
            swapchain.images = unsafe { swapchain.functor.get_swapchain_images(raw) }
                .map_err(crate::vulkan::map_host_device_oom_err)?;
            swapchain.image_last_presented = vec![0; swapchain.images.len()];
            // DXGI acquisition pacing: https://github.com/gfx-rs/wgpu/issues/8310
            if cfg!(target_os = "windows") {
                swapchain.fence = Some(unsafe { device.shared.raw.create_fence(
                    &vk::FenceCreateInfo::default(), None)
                    .map_err(crate::vulkan::map_host_device_oom_err)? });
            }
            // Shared images never return to acquisition. A small bounded pool
            // retires present semaphores via explicit present fences instead.
            let slots = if shared { 4 } else { swapchain.images.len() };
            for i in 0..slots {
                if shared {
                    let fence = unsafe { device.shared.raw.create_fence(
                        &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)
                        .map_err(map_host_device_oom_and_lost_err)? };
                    swapchain.present_fences.push(fence);
                    swapchain.present_pending.push(false);
                }
                if !shared || i == 0 {
                    swapchain.acquire_semaphores.push(Arc::new(Mutex::new(
                        SwapchainAcquireSemaphore::new(&device.shared, i)?)));
                }
                swapchain.present_semaphores.push(Arc::new(Mutex::new(SwapchainPresentSemaphores::new(i))));
            }
            Ok(())
        })();
        if let Err(error) = setup {
            unsafe { swapchain.release_resources(device); }
            return Err(error);
        }
        Ok(swapchain)
    }

    #[cfg(windows)]
    fn display_hdr_info(&self) -> Option<wgt::DisplayHdrInfo> {
        self.hdr_source.as_ref()?.display_hdr_info()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub(crate) struct NativeSwapchain {
    shared: bool,
    shared_acquired: bool,
    retain_contents: bool,
    use_present_queue: bool,
    incremental_present: bool,
    frame_generation: u64,
    image_last_presented: Vec<u64>,
    present_state: PresentState,
    present_fences: Vec<vk::Fence>,
    present_pending: Vec<bool>,
    raw: vk::SwapchainKHR,
    functor: khr::swapchain::Device,
    device: Arc<DeviceShared>,
    images: Vec<vk::Image>,
    /// Fence used to wait on the acquired image.
    fence: Option<vk::Fence>,
    config: crate::SurfaceConfiguration,

    /// Semaphores used between image acquisition and the first submission
    /// that uses that image. This is indexed using [`next_acquire_index`].
    ///
    /// Because we need to provide this to [`vkAcquireNextImageKHR`], we haven't
    /// received the swapchain image index for the frame yet, so we cannot use
    /// that to index it.
    ///
    /// Before we pass this to [`vkAcquireNextImageKHR`], we ensure that we wait on
    /// the submission indicated by [`previously_used_submission_index`]. This ensures
    /// the semaphore is no longer in use before we use it.
    ///
    /// [`next_acquire_index`]: NativeSwapchain::next_acquire_index
    /// [`vkAcquireNextImageKHR`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkAcquireNextImageKHR
    /// [`previously_used_submission_index`]: SwapchainAcquireSemaphore::previously_used_submission_index
    acquire_semaphores: Vec<Arc<Mutex<SwapchainAcquireSemaphore>>>,
    /// The next presentation slot (and acquire semaphore for ordinary images).
    ///
    /// This is incremented each time we acquire a new image, and wraps around
    /// to 0 when it reaches the end of `present_semaphores`. Shared images
    /// retain a single acquire semaphore for their one-time acquisition.
    ///
    /// [`acquire_semaphores`]: NativeSwapchain::acquire_semaphores
    next_acquire_index: usize,

    /// Semaphore sets used between all submissions that write to an image and
    /// the presentation of that image.
    ///
    /// This is indexed by the swapchain image index returned by
    /// [`vkAcquireNextImageKHR`].
    ///
    /// We know it is safe to use these semaphores because use them
    /// _after_ the acquire semaphore. Because the acquire semaphore
    /// has been signaled, the previous presentation using that image
    /// is known-finished, so this semaphore is no longer in use.
    ///
    /// [`vkAcquireNextImageKHR`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkAcquireNextImageKHR
    present_semaphores: Vec<Arc<Mutex<SwapchainPresentSemaphores>>>,

    /// The present timing information which will be set in the next call to [`present()`](crate::Queue::present()).
    ///
    /// # Safety
    ///
    /// This must only be set if [`wgt::Features::VULKAN_GOOGLE_DISPLAY_TIMING`] is enabled, and
    /// so the VK_GOOGLE_display_timing extension is present.
    next_present_time: Option<vk::PresentTimeGOOGLE>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RetainedAcquire {
    index: u32,
    slot: usize,
    suboptimal: bool,
}

#[derive(Default)]
struct PresentState {
    initialized: bool,
    error: Option<crate::SurfaceError>,
    retained_acquire: Option<RetainedAcquire>,
}

pub(crate) fn clamp_damage_rects(
    damage: &[wgt::SurfaceDamageRect],
    extent: wgt::Extent3d,
) -> Vec<vk::RectLayerKHR> {
    let max_w = extent.width as i64;
    let max_h = extent.height as i64;
    let mut out = Vec::with_capacity(damage.len());
    for rect in damage {
        let x0 = (rect.x as i64).clamp(0, max_w);
        let y0 = (rect.y as i64).clamp(0, max_h);
        let x1 = (rect.x as i64 + rect.width as i64).clamp(x0, max_w);
        let y1 = (rect.y as i64 + rect.height as i64).clamp(y0, max_h);
        if x1 > x0 && y1 > y0 {
            out.push(vk::RectLayerKHR {
                offset: vk::Offset2D { x: x0 as i32, y: y0 as i32 },
                extent: vk::Extent2D { width: (x1 - x0) as u32, height: (y1 - y0) as u32 },
                layer: 0,
            });
        }
    }
    out
}

impl PresentState {
    fn check(&self) -> Result<(), crate::SurfaceError> {
        self.error.clone().map_or(Ok(()), Err)
    }

    fn take_retained(&mut self) -> Result<Option<RetainedAcquire>, crate::SurfaceError> {
        self.check()?;
        Ok(self.retained_acquire.take())
    }

    fn latch_outdated(&mut self) {
        self.retained_acquire = None;
        if self.error.is_none() {
            self.error = Some(crate::SurfaceError::Outdated);
        }
    }

    fn discard(
        &mut self,
        shared: bool,
        acquired: RetainedAcquire,
        acquire_unused: bool,
        present_unused: bool,
    ) {
        if shared {
            if !present_unused || (!self.initialized && !acquire_unused) {
                self.latch_outdated();
            }
        } else if acquire_unused && present_unused {
            debug_assert!(self.retained_acquire.is_none());
            self.retained_acquire = Some(acquired);
        } else {
            self.latch_outdated();
        }
    }

    fn complete(
        &mut self,
        result: Result<bool, vk::Result>,
        fence_pending: Option<&mut bool>,
    ) -> Result<bool, crate::SurfaceError> {
        if let Some(pending) = fence_pending {
            // These rejected presents still enqueue the semaphore waits and
            // present fence. Retire them before destroying the old swapchain.
            *pending = matches!(result, Ok(_) | Err(vk::Result::ERROR_OUT_OF_DATE_KHR
                | vk::Result::ERROR_SURFACE_LOST_KHR
                | vk::Result::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT));
        }
        match result {
            Ok(suboptimal) => {
                self.initialized = true;
                Ok(suboptimal)
            }
            Err(error) => {
                let error = match error {
                    vk::Result::ERROR_OUT_OF_DATE_KHR => crate::SurfaceError::Outdated,
                    vk::Result::ERROR_SURFACE_LOST_KHR => crate::SurfaceError::Lost,
                    other => map_host_device_oom_and_lost_err(other).into(),
                };
                self.retained_acquire = None;
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }
}

impl Drop for NativeSwapchain {
    fn drop(&mut self) {
        unsafe {
            self.functor.destroy_swapchain(self.raw, None);
        }
    }
}

impl Swapchain for NativeSwapchain {
    unsafe fn release_resources(&mut self, device: &crate::vulkan::Device) {
        profiling::scope!("Swapchain::release_resources");
        self.present_state.retained_acquire = None;
        {
            profiling::scope!("vkDeviceWaitIdle");
            // We need to also wait until all presentation work is done. Because there is no way to portably wait until
            // the presentation work is done, we are forced to wait until the device is idle.
            let _submit = device.shared.submit_lock.lock();
            let _present = device.shared.present_queue_lock.lock();
            let _ = unsafe {
                device
                    .shared
                    .raw
                    .device_wait_idle()
                    .map_err(map_host_device_oom_and_lost_err)
            };
        };

        for (index, fence) in self.present_fences.drain(..).enumerate() {
            unsafe {
                if self.present_pending[index] { let _ = device.shared.raw.wait_for_fences(&[fence], true, u64::MAX); }
                device.shared.raw.destroy_fence(fence, None);
            }
        }
        if let Some(fence) = self.fence {
            unsafe { device.shared.raw.destroy_fence(fence, None) }
        }

        // We cannot take this by value, as the function returns `self`.
        for semaphore in self.acquire_semaphores.drain(..) {
            let arc_removed = Arc::into_inner(semaphore).expect(
                "Trying to destroy a SwapchainAcquireSemaphore that is still in use by a SurfaceTexture",
            );
            let mutex_removed = arc_removed.into_inner();

            unsafe { mutex_removed.destroy(&device.shared.raw) };
        }

        for semaphore in self.present_semaphores.drain(..) {
            let arc_removed = Arc::into_inner(semaphore).expect(
                "Trying to destroy a SwapchainPresentSemaphores that is still in use by a SurfaceTexture",
            );
            let mutex_removed = arc_removed.into_inner();

            unsafe { mutex_removed.destroy(&device.shared.raw) };
        }
    }

    unsafe fn acquire(
        &mut self,
        timeout: Option<core::time::Duration>,
        fence: &crate::vulkan::Fence,
    ) -> Result<crate::AcquiredSurfaceTexture<crate::api::Vulkan>, crate::SurfaceError> {
        // Queue::present cannot return a recoverable status to the caller.
        // Shared images bypass vkAcquireNextImageKHR after their first acquire,
        // so surface errors must remain visible here until reconfiguration.
        if let Some(retained) = self.present_state.take_retained()? {
            let acquire_semaphore_arc = self.acquire_semaphores[retained.slot].clone();
            return Ok(self.finish_acquire(
                retained.index,
                retained.suboptimal,
                retained.slot,
                acquire_semaphore_arc,
            ));
        }
        let mut timeout_ns = match timeout {
            Some(duration) => duration.as_nanos() as u64,
            None => u64::MAX,
        };

        // AcquireNextImageKHR on Android (prior to Android 11) doesn't support timeouts
        // and will also log verbose warnings if tying to use a timeout.
        //
        // Android 10 implementation for reference:
        // https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-mainline-10.0.0_r13/vulkan/libvulkan/swapchain.cpp#1426
        // Android 11 implementation for reference:
        // https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-mainline-11.0.0_r45/vulkan/libvulkan/swapchain.cpp#1438
        //
        // Android 11 corresponds to an SDK_INT/ro.build.version.sdk of 30
        if cfg!(target_os = "android") && self.device.instance.android_sdk_version < 30 {
            timeout_ns = u64::MAX;
        }

        if self.shared {
            // Poll only: a saturated presentation pool causes resampling on the
            // next callback rather than blocking input behind old frames.
            if !unsafe { self.device.raw.get_fence_status(self.present_fences[self.next_acquire_index]) }
                .map_err(map_host_device_oom_and_lost_err)? { return Err(crate::SurfaceError::Timeout); }
            timeout_ns = 0;
        }
        let slot = self.next_acquire_index;
        let acquire_semaphore_arc = if self.shared { self.acquire_semaphores[0].clone() }
            else { self.get_acquire_semaphore() };
        // Nothing should be using this, so we don't block, but panic if we fail to lock.
        let acquire_semaphore_guard = acquire_semaphore_arc
            .try_lock()
            .expect("Failed to lock a SwapchainSemaphores.");

        // Wait for all commands writing to the previously acquired image to
        // complete.
        //
        // Almost all the steps in the usual acquire-draw-present flow are
        // asynchronous: they get something started on the presentation engine
        // or the GPU, but on the CPU, control returns immediately. Without some
        // sort of intervention, the CPU could crank out frames much faster than
        // the presentation engine can display them.
        //
        // This is the intervention: if any submissions drew on this image, and
        // thus waited for `locked_swapchain_semaphores.acquire`, wait for all
        // of them to finish, thus ensuring that it's okay to pass `acquire` to
        // `vkAcquireNextImageKHR` again.
        // Shared images are acquired only once, so their acquire semaphore
        // is never signaled again. Reusing the retained image in queue order
        // needs no host wait for semaphore reuse. The present-slot fence above
        // still protects each recycled presentation semaphore.
        let completed = (self.shared && self.shared_acquired) || self.device.wait_for_fence(
            fence,
            acquire_semaphore_guard.previously_used_submission_index,
            timeout_ns,
        )?;
        if !completed {
            return Err(crate::SurfaceError::Timeout);
        }

        let acquire_fence = self.fence.unwrap_or_else(vk::Fence::null);

        // will block if no image is available
        let (index, suboptimal) = if self.shared && self.shared_acquired {
            (0, false)
        } else { match unsafe {
            profiling::scope!("vkAcquireNextImageKHR");
            self.functor.acquire_next_image(
                self.raw,
                timeout_ns,
                acquire_semaphore_guard.acquire,
                acquire_fence,
            )
        } {
            // We treat `VK_SUBOPTIMAL_KHR` as `VK_SUCCESS` on Android.
            // See the comment in `Queue::present`.
            #[cfg(target_os = "android")]
            Ok((index, _)) => (index, false),
            #[cfg(not(target_os = "android"))]
            Ok(pair) => pair,
            Err(error) => {
                return match error {
                    vk::Result::TIMEOUT => Err(crate::SurfaceError::Timeout),
                    vk::Result::NOT_READY | vk::Result::ERROR_OUT_OF_DATE_KHR => {
                        Err(crate::SurfaceError::Outdated)
                    }
                    vk::Result::ERROR_SURFACE_LOST_KHR => Err(crate::SurfaceError::Lost),
                    // We don't use VK_EXT_full_screen_exclusive
                    // VK_ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT
                    other => Err(map_host_device_oom_and_lost_err(other).into()),
                };
            }
        }

        };
        self.shared_acquired = true;
        if let Some(fence) = self.fence {
            unsafe {
                // The `wait_all` argument must be `true` to avoid crash on some Android devices. See https://github.com/gfx-rs/wgpu/pull/8769
                self.device
                    .raw
                    .wait_for_fences(&[fence], true, timeout_ns)
                    .map_err(map_host_device_oom_and_lost_err)?;

                self.device
                    .raw
                    .reset_fences(&[fence])
                    .map_err(map_host_device_oom_and_lost_err)?;
            }
        }

        drop(acquire_semaphore_guard);
        // We only advance the surface semaphores if we successfully acquired an image, otherwise
        // we should try to re-acquire using the same semaphores.
        self.advance_acquire_semaphore();

        // special case for Intel Vulkan returning bizarre values (ugh)
        if self.device.vendor_id == crate::auxil::db::intel::VENDOR && index > 0x100 {
            return Err(crate::SurfaceError::Outdated);
        }

        Ok(self.finish_acquire(index, suboptimal, slot, acquire_semaphore_arc))
    }

    unsafe fn discard_texture(
        &mut self,
        texture: crate::vulkan::SurfaceTexture,
    ) -> Result<(), crate::SurfaceError> {
        let metadata = texture
            .metadata
            .as_any()
            .downcast_ref::<NativeSurfaceTextureMetadata>()
            .unwrap();
        let acquire_unused = metadata.acquire_semaphores.lock().should_wait_for_acquire;
        let present_unused = metadata.present_semaphores.lock().present_index == 0;
        self.present_state.discard(
            self.shared,
            RetainedAcquire {
                index: texture.index,
                slot: metadata.slot,
                suboptimal: metadata.suboptimal,
            },
            acquire_unused,
            present_unused,
        );
        Ok(())
    }

    unsafe fn present(
        &mut self,
        queue: &crate::vulkan::Queue,
        texture: crate::vulkan::SurfaceTexture,
    ) -> Result<(), crate::SurfaceError> {
        unsafe { self.present_with_damage(queue, texture, &[]) }
    }

    unsafe fn present_with_damage(
        &mut self,
        queue: &crate::vulkan::Queue,
        texture: crate::vulkan::SurfaceTexture,
        damage: &[wgt::SurfaceDamageRect],
    ) -> Result<(), crate::SurfaceError> {
        let metadata = texture
            .metadata
            .as_any()
            .downcast_ref::<NativeSurfaceTextureMetadata>()
            .unwrap();
        let mut acquire_semaphore = metadata.acquire_semaphores.lock();
        let mut present_semaphores = metadata.present_semaphores.lock();

        let wait_semaphores = present_semaphores.get_present_wait_semaphores();

        if !self.shared { acquire_semaphore.end_semaphore_usage(); }
        present_semaphores.end_semaphore_usage();

        drop(acquire_semaphore);

        let swapchains = [self.raw];
        let image_indices = [texture.index];
        let vk_info = vk::PresentInfoKHR::default()
            .swapchains(&swapchains)
            .image_indices(&image_indices)
            .wait_semaphores(&wait_semaphores);

        let mut display_timing;
        let present_times;
        let vk_info = if let Some(present_time) = self.next_present_time.take() {
            debug_assert!(
                self.device
                    .features
                    .contains(wgt::Features::VULKAN_GOOGLE_DISPLAY_TIMING),
                "`next_present_time` should only be set if `VULKAN_GOOGLE_DISPLAY_TIMING` is enabled"
            );
            present_times = [present_time];
            display_timing = vk::PresentTimesInfoGOOGLE::default().times(&present_times);
            vk_info.push_next(&mut display_timing)
        } else {
            vk_info
        };

        let clamped_damage = clamp_damage_rects(damage, self.config.extent);
        let present_regions = [vk::PresentRegionKHR::default().rectangles(&clamped_damage)];
        let mut regions_info = vk::PresentRegionsKHR::default().regions(&present_regions);
        let vk_info = if self.incremental_present && !clamped_damage.is_empty() {
            vk_info.push_next(&mut regions_info)
        } else {
            vk_info
        };

        let fence = self.present_fences.get(metadata.slot).copied();
        let fences = fence.as_slice();
        let mut present_fence_info = vk::SwapchainPresentFenceInfoEXT::default().fences(fences);
        let vk_info = if self.shared {
            self.present_pending[metadata.slot] = false;
            unsafe { self.device.raw.reset_fences(fences) }.map_err(map_host_device_oom_and_lost_err)?;
            vk_info.push_next(&mut present_fence_info)
        } else { vk_info };
        let result = {
            profiling::scope!("vkQueuePresentKHR");
            if self.use_present_queue {
                if let Some(present_queue) = queue.present_queue {
                    let _guard = queue.device.present_queue_lock.lock();
                    unsafe { self.functor.queue_present(present_queue, &vk_info) }
                } else {
                    let _guard = queue.device.submit_lock.lock();
                    unsafe { self.functor.queue_present(queue.raw, &vk_info) }
                }
            } else {
                let _guard = queue.device.submit_lock.lock();
                unsafe { self.functor.queue_present(queue.raw, &vk_info) }
            }
        };
        let pending = if self.shared { Some(&mut self.present_pending[metadata.slot]) } else { None };
        let suboptimal = self.present_state.complete(result, pending)?;
        self.frame_generation = self.frame_generation.saturating_add(1);
        if let Some(slot) = self.image_last_presented.get_mut(texture.index as usize) {
            *slot = self.frame_generation;
        }
        if suboptimal {
            #[cfg(not(target_os = "android"))]
            log::debug!("Suboptimal present of frame {}", texture.index);
        }
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl NativeSwapchain {
    pub(crate) fn as_raw(&self) -> vk::SwapchainKHR {
        self.raw
    }

    pub fn time_next_present(&mut self, present_id: u32) -> bool {
        if !self.device.features.contains(wgt::Features::VULKAN_GOOGLE_DISPLAY_TIMING) || self.shared {
            return false;
        }
        self.next_present_time = Some(vk::PresentTimeGOOGLE { present_id, desired_present_time: 0 });
        true
    }

    pub fn past_presentation_timings(&self) -> Vec<vk::PastPresentationTimingGOOGLE> {
        if !self.device.features.contains(wgt::Features::VULKAN_GOOGLE_DISPLAY_TIMING) {
            return Vec::new();
        }
        let timing = ash::google::display_timing::Device::new(&self.device.instance.raw, &self.device.raw);
        unsafe { timing.get_past_presentation_timing(self.raw) }.unwrap_or_default()
    }

    pub fn set_next_present_time(&mut self, present_timing: vk::PresentTimeGOOGLE) {
        let features = wgt::Features::VULKAN_GOOGLE_DISPLAY_TIMING;
        if self.device.features.contains(features) {
            self.next_present_time = Some(present_timing);
        } else {
            // Ideally we'd use something like `device.required_features` here, but that's in `wgpu-core`, which we are a dependency of
            panic!(
                concat!(
                    "Tried to set display timing properties ",
                    "without the corresponding feature ({:?}) enabled."
                ),
                features
            );
        }
    }

    /// Mark the current frame finished, advancing to the next acquire semaphore.
    fn advance_acquire_semaphore(&mut self) {
        let semaphore_count = self.present_semaphores.len();
        self.next_acquire_index = (self.next_acquire_index + 1) % semaphore_count;
    }

    /// Get the next acquire semaphore that should be used with this swapchain.
    fn get_acquire_semaphore(&self) -> Arc<Mutex<SwapchainAcquireSemaphore>> {
        self.acquire_semaphores[self.next_acquire_index].clone()
    }

    /// Get the set of present semaphores that should be used with the given image index.
    fn get_present_semaphores(&self, index: u32) -> Arc<Mutex<SwapchainPresentSemaphores>> {
        self.present_semaphores[index as usize].clone()
    }

    fn finish_acquire(
        &self,
        index: u32,
        suboptimal: bool,
        slot: usize,
        acquire_semaphore_arc: Arc<Mutex<SwapchainAcquireSemaphore>>,
    ) -> crate::AcquiredSurfaceTexture<crate::api::Vulkan> {
        let present_semaphore_arc = self.get_present_semaphores(if self.shared { slot as u32 } else { index });
        let identity = self.device.texture_identity_factory.next();
        let last_presented = self
            .image_last_presented
            .get(index as usize)
            .copied()
            .unwrap_or(0);
        let buffer_age = if last_presented == 0 {
            0
        } else {
            self.frame_generation
                .saturating_sub(last_presented)
                .saturating_add(1)
                .min(u32::MAX as u64) as u32
        };
        let retained_initialized = self.retain_contents && !self.shared && last_presented != 0;
        let texture = crate::vulkan::SurfaceTexture {
            index,
            buffer_age,
            texture: crate::vulkan::Texture {
                shared_present: self.shared,
                shared_initialized: self.present_state.initialized,
                retained_initialized,
                raw: self.images[index as usize],
                drop_guard: None,
                memory: crate::vulkan::TextureMemory::External,
                format: self.config.format,
                copy_size: crate::CopyExtent {
                    width: self.config.extent.width,
                    height: self.config.extent.height,
                    depth: 1,
                },
                identity,
            },
            metadata: Box::new(NativeSurfaceTextureMetadata {
                slot,
                suboptimal,
                acquire_semaphores: acquire_semaphore_arc,
                present_semaphores: present_semaphore_arc,
            }),
        };
        crate::AcquiredSurfaceTexture {
            texture,
            suboptimal,
        }
    }
}

/// Semaphore used to acquire a swapchain image.
#[derive(Debug)]
struct SwapchainAcquireSemaphore {
    /// A semaphore that is signaled when this image is safe for us to modify.
    ///
    /// When [`vkAcquireNextImageKHR`] returns the index of the next swapchain
    /// image that we should use, that image may actually still be in use by the
    /// presentation engine, and is not yet safe to modify. However, that
    /// function does accept a semaphore that it will signal when the image is
    /// indeed safe to begin messing with.
    ///
    /// This semaphore is:
    ///
    /// - waited for by the first queue submission to operate on this image
    ///   since it was acquired, and
    ///
    /// - signaled by [`vkAcquireNextImageKHR`] when the acquired image is ready
    ///   for us to use.
    ///
    /// [`vkAcquireNextImageKHR`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkAcquireNextImageKHR
    acquire: vk::Semaphore,

    /// True if the next command submission operating on this image should wait
    /// for [`acquire`].
    ///
    /// We must wait for `acquire` before drawing to this swapchain image, but
    /// because `wgpu-hal` queue submissions are always strongly ordered, only
    /// the first submission that works with a swapchain image actually needs to
    /// wait. We set this flag when this image is acquired, and clear it the
    /// first time it's passed to [`Queue::submit`] as a surface texture.
    ///
    /// Additionally, semaphores can only be waited on once, so we need to ensure
    /// that we only actually pass this semaphore to the first submission that
    /// uses that image.
    ///
    /// [`acquire`]: SwapchainAcquireSemaphore::acquire
    /// [`Queue::submit`]: crate::Queue::submit
    should_wait_for_acquire: bool,

    /// The fence value of the last command submission that wrote to this image.
    ///
    /// The next time we try to acquire this image, we'll block until
    /// this submission finishes, proving that [`acquire`] is ready to
    /// pass to `vkAcquireNextImageKHR` again.
    ///
    /// [`acquire`]: SwapchainAcquireSemaphore::acquire
    previously_used_submission_index: crate::FenceValue,
}

impl SwapchainAcquireSemaphore {
    fn new(device: &DeviceShared, index: usize) -> Result<Self, crate::DeviceError> {
        Ok(Self {
            acquire: device
                .new_binary_semaphore(&format!("SwapchainImageSemaphore: Index {index} acquire"))?,
            should_wait_for_acquire: true,
            previously_used_submission_index: 0,
        })
    }

    /// Sets the fence value which the next acquire will wait for. This prevents
    /// the semaphore from being used while the previous submission is still in flight.
    fn set_used_fence_value(&mut self, value: crate::FenceValue) {
        self.previously_used_submission_index = value;
    }

    /// Return the semaphore that commands drawing to this image should wait for, if any.
    ///
    /// This only returns `Some` once per acquisition; see
    /// [`SwapchainAcquireSemaphore::should_wait_for_acquire`] for details.
    fn get_acquire_wait_semaphore(&mut self) -> Option<vk::Semaphore> {
        if self.should_wait_for_acquire {
            self.should_wait_for_acquire = false;
            Some(self.acquire)
        } else {
            None
        }
    }

    /// Indicates the cpu-side usage of this semaphore has finished for the frame,
    /// so reset internal state to be ready for the next frame.
    fn end_semaphore_usage(&mut self) {
        // Reset the acquire semaphore, so that the next time we acquire this
        // image, we can wait for it again.
        self.should_wait_for_acquire = true;
    }

    unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_semaphore(self.acquire, None);
        }
    }
}

#[derive(Debug)]
struct SwapchainPresentSemaphores {
    /// A pool of semaphores for ordering presentation after drawing.
    ///
    /// The first [`present_index`] semaphores in this vector are:
    ///
    /// - all waited on by the call to [`vkQueuePresentKHR`] that presents this
    ///   image, and
    ///
    /// - each signaled by some [`vkQueueSubmit`] queue submission that draws to
    ///   this image, when the submission finishes execution.
    ///
    /// This vector accumulates one semaphore per submission that writes to this
    /// image. This is awkward, but hard to avoid: [`vkQueuePresentKHR`]
    /// requires a semaphore to order it with respect to drawing commands, and
    /// we can't attach new completion semaphores to a command submission after
    /// it's been submitted. This means that, at submission time, we must create
    /// the semaphore we might need if the caller's next action is to enqueue a
    /// presentation of this image.
    ///
    /// An alternative strategy would be for presentation to enqueue an empty
    /// submit, ordered relative to other submits in the usual way, and
    /// signaling a single presentation semaphore. But we suspect that submits
    /// are usually expensive enough, and semaphores usually cheap enough, that
    /// performance-sensitive users will avoid making many submits, so that the
    /// cost of accumulated semaphores will usually be less than the cost of an
    /// additional submit.
    ///
    /// Only the first [`present_index`] semaphores in the vector are actually
    /// going to be signalled by submitted commands, and need to be waited for
    /// by the next present call. Any semaphores beyond that index were created
    /// for prior presents and are simply being retained for recycling.
    ///
    /// [`present_index`]: SwapchainPresentSemaphores::present_index
    /// [`vkQueuePresentKHR`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkQueuePresentKHR
    /// [`vkQueueSubmit`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkQueueSubmit
    present: Vec<vk::Semaphore>,

    /// The number of semaphores in [`present`] to be signalled for this submission.
    ///
    /// [`present`]: SwapchainPresentSemaphores::present
    present_index: usize,

    /// Which image this semaphore set is used for.
    frame_index: usize,
}

impl SwapchainPresentSemaphores {
    pub fn new(frame_index: usize) -> Self {
        Self {
            present: Vec::new(),
            present_index: 0,
            frame_index,
        }
    }

    /// Return the semaphore that the next submission that writes to this image should
    /// signal when it's done.
    ///
    /// See [`SwapchainPresentSemaphores::present`] for details.
    fn get_submit_signal_semaphore(
        &mut self,
        device: &DeviceShared,
    ) -> Result<vk::Semaphore, crate::DeviceError> {
        // Try to recycle a semaphore we created for a previous presentation.
        let sem = match self.present.get(self.present_index) {
            Some(sem) => *sem,
            None => {
                let sem = device.new_binary_semaphore(&format!(
                    "SwapchainImageSemaphore: Image {} present semaphore {}",
                    self.frame_index, self.present_index
                ))?;
                self.present.push(sem);
                sem
            }
        };

        self.present_index += 1;

        Ok(sem)
    }

    /// Indicates the cpu-side usage of this semaphore has finished for the frame,
    /// so reset internal state to be ready for the next frame.
    fn end_semaphore_usage(&mut self) {
        // Reset the index to 0, so that the next time we get a semaphore, we
        // start from the beginning of the list.
        self.present_index = 0;
    }

    /// Return the semaphores that a presentation of this image should wait on.
    ///
    /// Return a slice of semaphores that the call to [`vkQueueSubmit`] that
    /// ends this image's acquisition should wait for. See
    /// [`SwapchainPresentSemaphores::present`] for details.
    ///
    /// Reset `self` to be ready for the next acquisition cycle.
    ///
    /// [`vkQueueSubmit`]: https://registry.khronos.org/vulkan/specs/1.3-extensions/html/vkspec.html#vkQueueSubmit
    fn get_present_wait_semaphores(&mut self) -> Vec<vk::Semaphore> {
        self.present[0..self.present_index].to_vec()
    }

    unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            for sem in &self.present {
                device.destroy_semaphore(*sem, None);
            }
        }
    }
}

#[derive(Debug)]
struct NativeSurfaceTextureMetadata {
    slot: usize,
    suboptimal: bool,
    acquire_semaphores: Arc<Mutex<SwapchainAcquireSemaphore>>,
    present_semaphores: Arc<Mutex<SwapchainPresentSemaphores>>,
}

impl SurfaceTextureMetadata for NativeSurfaceTextureMetadata {
    fn get_semaphore_guard(&self) -> Box<dyn SwapchainSubmissionSemaphoreGuard + '_> {
        Box::new(NativeSwapchainSubmissionSemaphoreGuard {
            acquire_semaphore_guard: self
                .acquire_semaphores
                .try_lock()
                .expect("Failed to lock surface acquire semaphore"),
            present_semaphores_guard: self
                .present_semaphores
                .try_lock()
                .expect("Failed to lock surface present semaphores"),
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct NativeSwapchainSubmissionSemaphoreGuard<'a> {
    acquire_semaphore_guard: MutexGuard<'a, SwapchainAcquireSemaphore>,
    present_semaphores_guard: MutexGuard<'a, SwapchainPresentSemaphores>,
}

impl<'a> SwapchainSubmissionSemaphoreGuard for NativeSwapchainSubmissionSemaphoreGuard<'a> {
    fn set_used_fence_value(&mut self, value: u64) {
        self.acquire_semaphore_guard.set_used_fence_value(value);
    }

    fn get_acquire_wait_semaphore(&mut self) -> Option<SemaphoreType> {
        self.acquire_semaphore_guard
            .get_acquire_wait_semaphore()
            .map(SemaphoreType::Binary)
    }

    fn get_submit_signal_semaphore(
        &mut self,
        device: &DeviceShared,
    ) -> Result<SemaphoreType, crate::DeviceError> {
        self.present_semaphores_guard
            .get_submit_signal_semaphore(device)
            .map(SemaphoreType::Binary)
    }
}
