use ctk_runtime::router::{PenContactPhase, PenDeviceDescriptor, PenSample, PenToolKind};
use ctk_runtime::state::PopupSurface;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use wayland_client::backend::ObjectId;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_tool_v2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TabletSurface {
    #[default]
    None,
    Toplevel,
    Popup(PopupSurface),
}

impl TabletSurface {
    pub(crate) fn popup(self) -> Option<PopupSurface> {
        match self {
            Self::Popup(ps) => Some(ps),
            Self::None | Self::Toplevel => None,
        }
    }

    pub(crate) fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Default)]
pub(crate) struct TabletMetadata {
    pub(crate) name: String,
    pub(crate) vid: Option<u32>,
    pub(crate) pid: Option<u32>,
    indirect_pointer: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ToolState {
    pub(crate) device_id: u64,
    tool_type: PenToolKind,
    pub(crate) hardware_serial: u64,
    pub(crate) hardware_id_wacom: u64,
    pub(crate) has_pressure: bool,
    pub(crate) has_tilt: bool,
    pub(crate) has_rotation: bool,
    pub(crate) has_distance: bool,
    pub(crate) active_tablet: Option<ObjectId>,
    pub(crate) surface: TabletSurface,
    is_down: bool,
    pub(crate) pending_down: bool,
    pub(crate) pending_down_serial: Option<u32>,
    pub(crate) pending_up: bool,
    pub(crate) pending_leave: bool,
    pub(crate) pending_motion: bool,
    pub(crate) logical_position: [f32; 2],
    pub(crate) pressure: f32,
    pub(crate) tilt_deg: [f32; 2],
    pub(crate) rotation_deg: f32,
    pub(crate) distance: f32,
    pub(crate) buttons: Vec<(u32, bool)>,
    pub(crate) button_serials: Vec<(u32, bool, u32)>,
    descriptor: Option<Arc<PenDeviceDescriptor>>,
}

impl ToolState {
    fn new(device_id: u64) -> Self {
        Self {
            device_id,
            tool_type: PenToolKind::Pen,
            hardware_serial: 0,
            hardware_id_wacom: 0,
            has_pressure: false,
            has_tilt: false,
            has_rotation: false,
            has_distance: false,
            active_tablet: None,
            surface: TabletSurface::None,
            is_down: false,
            pending_down: false,
            pending_down_serial: None,
            pending_up: false,
            pending_leave: false,
            pending_motion: false,
            logical_position: [0.0, 0.0],
            pressure: 0.0,
            tilt_deg: [0.0, 0.0],
            rotation_deg: 0.0,
            distance: 0.0,
            buttons: Vec::new(),
            button_serials: Vec::new(),
            descriptor: None,
        }
    }

    pub(crate) fn set_type(&mut self, kind: zwp_tablet_tool_v2::Type) {
        self.tool_type = match kind {
            zwp_tablet_tool_v2::Type::Eraser => PenToolKind::Eraser,
            _ => PenToolKind::Pen,
        };
    }

    fn ensure_descriptor(&mut self, tablet: Option<&TabletMetadata>) -> Arc<PenDeviceDescriptor> {
        if let Some(desc) = &self.descriptor {
            return Arc::clone(desc);
        }
        let vendor_hex = tablet.and_then(|t| t.vid).map(|v| format!("{v:04x}"));
        let product_hex = tablet.and_then(|t| t.pid).map(|p| format!("{p:04x}"));
        let name = tablet
            .filter(|t| !t.name.is_empty())
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Wayland Tablet".to_owned());
        let indirect_pointer = tablet.is_some_and(|t| t.indirect_pointer);
        let desc = Arc::new(PenDeviceDescriptor {
            device_id: self.device_id,
            vendor_hex,
            product_hex,
            name,
            hardware_serial: self.hardware_serial,
            hardware_id_wacom: self.hardware_id_wacom,
            indirect_pointer,
        });
        self.descriptor = Some(Arc::clone(&desc));
        desc
    }
}

#[derive(Default)]
pub(crate) struct TabletRegistry {
    pub(crate) tablets: HashMap<ObjectId, TabletMetadata>,
    pub(crate) tools: HashMap<ObjectId, ToolState>,
    next_device_id: u64,
    next_sequence: u64,
}

pub(crate) struct CommittedPenFrame {
    pub(crate) device_id: u64,
    pub(crate) surface: TabletSurface,
    pub(crate) logical_position: [f32; 2],
    pub(crate) sample: Option<PenSample>,
    pub(crate) button_serials: Vec<(u32, bool, u32)>,
    pub(crate) down_serial: Option<u32>,
    pub(crate) left: bool,
}

impl TabletRegistry {
    pub(crate) fn register_tablet(&mut self, id: ObjectId) {
        self.tablets.entry(id).or_default();
    }

    pub(crate) fn register_tool(&mut self, id: ObjectId) {
        let device_id = self.next_device_id.max(2);
        self.next_device_id = device_id + 1;
        self.tools.entry(id).or_insert_with(|| ToolState::new(device_id));
    }

    pub(crate) fn finalize_tablet(&mut self, id: &ObjectId) {
        if let Some(meta) = self.tablets.get_mut(id) {
            let vendor = meta.vid.map(|v| format!("{v:04x}"));
            let product = meta.pid.map(|p| format!("{p:04x}"));
            meta.indirect_pointer = tablet_is_indirect_pointer(
                Path::new("/sys/class/input"),
                vendor.as_deref(),
                product.as_deref(),
                &meta.name,
            );
        }
    }

    pub(crate) fn commit_frame(
        &mut self,
        tool_id: &ObjectId,
        content_origin_logical: [f32; 2],
        scale: f32,
        timestamp_ns: u64,
    ) -> Option<CommittedPenFrame> {
        let tool = self.tools.get_mut(tool_id)?;
        let device_id = tool.device_id;
        let device = if let Some(desc) = &tool.descriptor {
            Arc::clone(desc)
        } else {
            let tablet = tool
                .active_tablet
                .as_ref()
                .and_then(|tid| self.tablets.get(tid));
            tool.ensure_descriptor(tablet)
        };
        let buttons = std::mem::take(&mut tool.buttons);
        let button_serials = std::mem::take(&mut tool.button_serials);
        let down_serial = tool.pending_down_serial.take();
        let left = tool.pending_leave;
        let phase = if tool.pending_down {
            tool.is_down = true;
            Some(PenContactPhase::Down)
        } else if tool.pending_up {
            tool.is_down = false;
            Some(PenContactPhase::Up)
        } else if tool.pending_leave {
            if tool.is_down {
                tool.is_down = false;
                Some(PenContactPhase::Cancel)
            } else {
                None
            }
        } else if tool.is_down {
            Some(PenContactPhase::Move)
        } else if tool.pending_motion || tool.surface.is_active() {
            Some(PenContactPhase::Hover)
        } else {
            None
        };

        let surface = tool.surface;
        tool.pending_down = false;
        tool.pending_up = false;
        tool.pending_leave = false;
        tool.pending_motion = false;

        let logical_position = tool.logical_position;
        let sample = phase.map(|phase| {
            self.next_sequence += 1;
            PenSample {
                device,
                sequence: self.next_sequence,
                timestamp_ns,
                phase,
                position_physical: [
                    (logical_position[0] - content_origin_logical[0]) * scale,
                    (logical_position[1] - content_origin_logical[1]) * scale,
                ],
                pressure: if tool.has_pressure {
                    tool.pressure
                } else if tool.is_down {
                    1.0
                } else {
                    0.0
                },
                tilt_radians: [
                    tool.tilt_deg[0].to_radians(),
                    tool.tilt_deg[1].to_radians(),
                ],
                twist_radians: tool.rotation_deg.to_radians(),
                distance: tool.distance,
                tool: tool.tool_type,
                has_tilt: tool.has_tilt,
                has_rotation: tool.has_rotation,
                buttons,
            }
        });

        Some(CommittedPenFrame {
            device_id,
            surface,
            logical_position,
            sample,
            button_serials,
            down_serial,
            left,
        })
    }
}

fn bit(bitmap: &str, index: usize) -> bool {
    let width = usize::BITS as usize;
    bitmap
        .split_whitespace()
        .rev()
        .nth(index / width)
        .and_then(|word| usize::from_str_radix(word, 16).ok())
        .is_some_and(|word| word & (1 << (index % width)) != 0)
}

fn tablet_is_indirect_pointer(
    root: &Path,
    vendor: Option<&str>,
    product: Option<&str>,
    name: &str,
) -> bool {
    let hex = |value: &str| u16::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok();
    let ids = vendor.and_then(hex).zip(product.and_then(hex));
    let mut matches = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if !entry.file_name().to_string_lossy().starts_with("input") {
            continue;
        }
        let path = entry.path();
        let read = |file| std::fs::read_to_string(path.join(file)).unwrap_or_default();
        let same_name = read("name").trim() == name;
        let same_ids = ids.is_some_and(|(vendor, product)| {
            hex(&read("id/vendor")) == Some(vendor) && hex(&read("id/product")) == Some(product)
        });
        if !(same_ids || (ids.is_none() && same_name)) {
            continue;
        }
        let keys = read("capabilities/key");
        if !bit(&keys, 0x140) && !bit(&keys, 0x141) {
            continue;
        }
        let properties = read("properties");
        matches.push((same_name, bit(&properties, 0)));
    }
    let exact_name = matches.iter().any(|(same_name, _)| *same_name);
    let mut matches = matches
        .iter()
        .filter(|(same_name, _)| !exact_name || *same_name)
        .peekable();
    matches.peek().is_some() && matches.all(|(_, indirect)| *indirect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use wayland_client::protocol::wl_callback::{self, WlCallback};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

    struct CountingAlloc;

    thread_local! {
        static ALLOC_TRACKING: Cell<bool> = const { Cell::new(false) };
        static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    }

    fn record_alloc() {
        let _ = ALLOC_TRACKING.try_with(|active| {
            if active.get() {
                let _ = ALLOC_COUNT.try_with(|count| count.set(count.get() + 1));
            }
        });
    }

    unsafe impl GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            record_alloc();
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            record_alloc();
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            record_alloc();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static TEST_ALLOC: CountingAlloc = CountingAlloc;

    struct AllocGuard;

    impl Drop for AllocGuard {
        fn drop(&mut self) {
            ALLOC_TRACKING.with(|active| active.set(false));
        }
    }

    fn count_heap_allocs<R>(f: impl FnOnce() -> R) -> (R, usize) {
        ALLOC_COUNT.with(|count| count.set(0));
        ALLOC_TRACKING.with(|active| active.set(true));
        let guard = AllocGuard;
        let result = f();
        drop(guard);
        let count = ALLOC_COUNT.with(Cell::get);
        (result, count)
    }

    struct DummyWaylandState;

    impl Dispatch<WlCallback, ()> for DummyWaylandState {
        fn event(
            _state: &mut Self,
            _proxy: &WlCallback,
            _event: wl_callback::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    #[test]
    fn tablet_flags_detects_indirect_pointer_property() {
        let root = std::env::temp_dir().join(format!("ctk-wayland-tablet-{}", std::process::id()));
        let input0 = root.join("input0");
        std::fs::create_dir_all(input0.join("id")).unwrap();
        std::fs::create_dir_all(input0.join("capabilities")).unwrap();
        std::fs::write(input0.join("name"), "Test Indirect Pen\n").unwrap();
        std::fs::write(input0.join("id/vendor"), "056a\n").unwrap();
        std::fs::write(input0.join("id/product"), "abcd\n").unwrap();
        std::fs::write(input0.join("capabilities/key"), "1 0 0 0 0 0\n").unwrap();
        std::fs::write(input0.join("properties"), "1\n").unwrap();
        let indirect = tablet_is_indirect_pointer(
            &root,
            Some("056a"),
            Some("abcd"),
            "Test Indirect Pen",
        );
        let _ = std::fs::remove_dir_all(&root);
        assert!(indirect);
    }

    #[test]
    fn warmed_native_tablet_sample_path_performs_zero_heap_allocations() {
        let (probe, probe_allocs) = count_heap_allocs(|| String::from("Wacom Intuos Pro"));
        assert_eq!(probe, "Wacom Intuos Pro");
        assert!(probe_allocs > 0);

        let (socket, _server) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let queue = conn.new_event_queue::<DummyWaylandState>();
        let qh = queue.handle();
        let tablet_proxy = conn.display().sync(&qh, ());
        let tool_proxy = conn.display().sync(&qh, ());
        let tablet_id = tablet_proxy.id();
        let tool_id = tool_proxy.id();
        assert_ne!(tablet_id, tool_id);

        let mut registry = TabletRegistry::default();
        registry.register_tablet(tablet_id.clone());
        let meta = registry.tablets.get_mut(&tablet_id).unwrap();
        meta.name = "Wacom Intuos Pro".to_owned();
        meta.vid = Some(0x056a);
        meta.pid = Some(0x0357);

        registry.register_tool(tool_id.clone());
        {
            let tool = registry.tools.get_mut(&tool_id).unwrap();
            tool.active_tablet = Some(tablet_id);
            tool.surface = TabletSurface::Toplevel;
            tool.has_pressure = true;
            tool.has_tilt = true;
            tool.has_rotation = true;
            tool.pending_down = true;
            tool.pending_down_serial = Some(7);
            tool.logical_position = [120.0, 240.0];
            tool.pressure = 0.5;
        }

        let warm = registry.commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_000).unwrap();
        let warm_sample = warm.sample.unwrap();
        assert_eq!(warm_sample.phase, PenContactPhase::Down);
        assert_eq!(warm_sample.device.name, "Wacom Intuos Pro");
        assert_eq!(warm_sample.device.vendor_hex.as_deref(), Some("056a"));
        assert_eq!(warm_sample.device.product_hex.as_deref(), Some("0357"));
        let warm_device = Arc::clone(&warm_sample.device);

        let (samples_emitted, allocs) = count_heap_allocs(|| {
            let mut emitted = 0usize;
            for step in 1..=64u32 {
                let tool = registry.tools.get_mut(&tool_id).unwrap();
                tool.logical_position = [120.0 + step as f32, 240.0 + step as f32 * 0.5];
                tool.pressure = 0.5 + (step as f32) * 0.005;
                tool.tilt_deg = [12.0, -8.0];
                tool.rotation_deg = step as f32;
                tool.pending_motion = true;

                let frame = registry
                    .commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_000 + u64::from(step) * 4_000)
                    .unwrap();
                assert!(frame.button_serials.is_empty());
                let sample = frame.sample.unwrap();
                assert_eq!(sample.phase, PenContactPhase::Move);
                assert!(sample.buttons.is_empty());
                assert!(Arc::ptr_eq(&sample.device, &warm_device));
                emitted += 1;
            }

            {
                let tool = registry.tools.get_mut(&tool_id).unwrap();
                tool.pending_up = true;
                tool.pressure = 0.0;
            }
            let up = registry.commit_frame(&tool_id, [0.0, 0.0], 2.0, 300_000).unwrap();
            let up_sample = up.sample.unwrap();
            assert_eq!(up_sample.phase, PenContactPhase::Up);
            assert!(Arc::ptr_eq(&up_sample.device, &warm_device));
            emitted += 1;

            for step in 1..=16u32 {
                let tool = registry.tools.get_mut(&tool_id).unwrap();
                tool.logical_position = [200.0 + step as f32, 260.0];
                tool.pending_motion = true;
                let hover = registry
                    .commit_frame(&tool_id, [0.0, 0.0], 2.0, 300_000 + u64::from(step) * 4_000)
                    .unwrap();
                let sample = hover.sample.unwrap();
                assert_eq!(sample.phase, PenContactPhase::Hover);
                assert!(Arc::ptr_eq(&sample.device, &warm_device));
                emitted += 1;
            }
            emitted
        });

        assert_eq!(samples_emitted, 81);
        assert_eq!(allocs, 0);
    }
}
