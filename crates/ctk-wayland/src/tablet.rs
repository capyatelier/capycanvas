use content_input::{Axes, BatchMeta, ContactNormalizer, ContentBatch, DeviceFeatures, DeviceIdentity, InputDevice, PenPhase, PressButton, Sample, SampleFlags, ToolKind};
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
    tool_type: ToolKind,
    pub(crate) hardware_serial: u64,
    pub(crate) hardware_id_wacom: u64,
    pub(crate) has_pressure: bool,
    pub(crate) has_tilt: bool,
    pub(crate) has_rotation: bool,
    pub(crate) has_distance: bool,
    pub(crate) active_tablet: Option<ObjectId>,
    pub(crate) surface: TabletSurface,
    is_down: bool,
    unframed: bool,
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
    pub(crate) button_serials: Vec<(u32, bool, u32)>,
    held_button: PressButton,
    device: Option<(Arc<InputDevice>, SampleFlags)>,
}

fn barrel_button(code: u32) -> Option<PressButton> {
    match code {
        0x14b => Some(PressButton::Middle),
        0x14c => Some(PressButton::Secondary),
        0x149 => Some(PressButton::Other),
        _ => None,
    }
}

impl ToolState {
    pub(crate) fn hover_position(&self) -> Option<[f32; 2]> {
        (!self.is_down).then_some(self.logical_position)
    }

    fn new(device_id: u64) -> Self {
        Self {
            device_id,
            tool_type: ToolKind::Pen,
            hardware_serial: 0,
            hardware_id_wacom: 0,
            has_pressure: false,
            has_tilt: false,
            has_rotation: false,
            has_distance: false,
            active_tablet: None,
            surface: TabletSurface::None,
            is_down: false,
            unframed: false,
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
            button_serials: Vec::new(),
            held_button: PressButton::Primary,
            device: None,
        }
    }

    pub(crate) fn set_type(&mut self, kind: zwp_tablet_tool_v2::Type) {
        self.tool_type = match kind {
            zwp_tablet_tool_v2::Type::Eraser => ToolKind::Eraser,
            _ => ToolKind::Pen,
        };
    }

    fn ensure_device(&mut self, tablet: Option<&TabletMetadata>) -> (Arc<InputDevice>, SampleFlags) {
        if let Some((device, flags)) = &self.device {
            return (Arc::clone(device), *flags);
        }
        let name = tablet.filter(|t| !t.name.is_empty()).map_or("Wayland Tablet", |t| t.name.as_str());
        let axes = [(self.has_pressure, Axes::PRESSURE), (self.has_tilt, Axes::TILT), (self.has_rotation, Axes::TWIST), (self.has_distance, Axes::DISTANCE)]
            .into_iter()
            .filter(|(present, _)| *present)
            .fold(Axes::default(), |axes, (_, axis)| Axes(axes.0 | axis.0));
        let device = Arc::new(InputDevice {
            identity: DeviceIdentity {
                vendor: tablet.and_then(|t| t.vid).and_then(|v| u16::try_from(v).ok()),
                product: tablet.and_then(|t| t.pid).and_then(|p| u16::try_from(p).ok()),
                name: name.into(),
                serial: self.hardware_serial,
                hardware_id: self.hardware_id_wacom,
                os_key: None,
            },
            ..InputDevice::pen(self.device_id, axes, DeviceFeatures::HOVER, 3)
        });
        let flags = [
            (tablet.is_some_and(|t| t.indirect_pointer), SampleFlags::INDIRECT_POINTER),
            (self.has_tilt, SampleFlags::MEASURED_TILT),
            (self.has_rotation, SampleFlags::BARREL_TWIST),
        ]
        .into_iter()
        .filter(|(present, _)| *present)
        .fold(SampleFlags::NONE, |flags, (_, flag)| SampleFlags(flags.0 | flag.0));
        self.device = Some((Arc::clone(&device), flags));
        (device, flags)
    }
}

#[derive(Default)]
pub(crate) struct TabletRegistry {
    pub(crate) tablets: HashMap<ObjectId, TabletMetadata>,
    pub(crate) tools: HashMap<ObjectId, ToolState>,
    next_device_id: u64,
    clock: crate::clock::WaylandEventClock,
    normalizer: ContactNormalizer,
}

pub(crate) struct CommittedPenFrame {
    pub(crate) device_id: u64,
    pub(crate) surface: TabletSurface,
    pub(crate) logical_position: [f32; 2],
    pub(crate) batch: Option<ContentBatch>,
    pub(crate) button_serials: Vec<(u32, bool, u32)>,
    pub(crate) down_serial: Option<u32>,
    pub(crate) left: bool,
}

impl TabletRegistry {
    pub(crate) fn register_tablet(&mut self, id: ObjectId) {
        self.tablets.entry(id).or_default();
    }

    pub(crate) fn part(&mut self, id: &ObjectId) -> Option<&mut ToolState> {
        let tool = self.tools.get_mut(id)?;
        tool.unframed = true;
        Some(tool)
    }

    pub(crate) fn unframed_tools(&self) -> Vec<ObjectId> {
        self.tools.iter().filter(|(_, tool)| tool.unframed).map(|(id, _)| id.clone()).collect()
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
        event_ms: u32,
        receipt_ns: u64,
    ) -> Option<CommittedPenFrame> {
        let tool = self.tools.get_mut(tool_id).filter(|tool| tool.unframed)?;
        tool.unframed = false;
        let timestamp_ns = self.clock.timestamp_ns(event_ms, receipt_ns);
        let device_id = tool.device_id;
        let tablet = tool.active_tablet.as_ref().and_then(|tid| self.tablets.get(tid));
        let (device, flags) = tool.ensure_device(tablet);
        let button_serials = std::mem::take(&mut tool.button_serials);
        for &(code, pressed, _) in &button_serials {
            match barrel_button(code) {
                Some(button) if pressed => tool.held_button = button,
                Some(button) if tool.held_button == button => tool.held_button = PressButton::Primary,
                _ => {}
            }
        }
        let down_serial = tool.pending_down_serial.take();
        let left = tool.pending_leave;
        let phase = if tool.pending_down {
            tool.is_down = true;
            Some(PenPhase::Down)
        } else if tool.pending_up {
            tool.is_down = false;
            Some(PenPhase::Up)
        } else if tool.pending_leave {
            if tool.is_down {
                tool.is_down = false;
                Some(PenPhase::Cancel)
            } else {
                None
            }
        } else if tool.is_down {
            Some(PenPhase::Move)
        } else if tool.pending_motion || tool.surface.is_active() {
            Some(PenPhase::Hover)
        } else {
            None
        };

        let surface = tool.surface;
        tool.pending_down = false;
        tool.pending_up = false;
        tool.pending_leave = false;
        tool.pending_motion = false;

        let logical_position = tool.logical_position;
        let tool_type = tool.tool_type;
        let held_button = tool.held_button;
        let sample = phase.map(|phase| Sample {
            position: [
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
            tilt: [tool.tilt_deg[0].to_radians(), tool.tilt_deg[1].to_radians()],
            twist: tool.rotation_deg.to_radians(),
            distance: tool.distance,
            time_ns: timestamp_ns,
            phase,
            estimate: None,
        });
        let batch = sample.and_then(|sample| {
            let meta = BatchMeta::new(device, device_id, tool_type, flags, timestamp_ns).with_button(held_button);
            self.normalizer.normalize_real_one(meta, sample)
        });

        Some(CommittedPenFrame {
            device_id,
            surface,
            logical_position,
            batch,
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
#[path = "../../ctk-runtime/tests/support/count_allocations.rs"]
mod allocations;

#[cfg(test)]
mod tests {
    use super::*;
    use super::allocations::count_heap_allocs;
    use wayland_client::protocol::wl_callback::{self, WlCallback};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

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
    fn act_p_barrel_buttons_ride_on_pen_frames_until_released() {
        let (socket, _server) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let queue = conn.new_event_queue::<DummyWaylandState>();
        let tool_id = conn.display().sync(&queue.handle(), ()).id();
        let mut registry = TabletRegistry::default();
        registry.register_tool(tool_id.clone());
        registry.part(&tool_id).unwrap().surface = TabletSurface::Toplevel;
        let mut frame = |buttons: &[(u32, bool)]| {
            let tool = registry.part(&tool_id).unwrap();
            tool.button_serials.extend(buttons.iter().map(|&(code, pressed)| (code, pressed, 1)));
            tool.pending_motion = true;
            registry.commit_frame(&tool_id, [0.0, 0.0], 1.0, 1, 1).unwrap().batch.unwrap().button()
        };
        assert_eq!(frame(&[]), PressButton::Primary);
        assert_eq!(frame(&[(0x14b, true)]), PressButton::Middle, "the lower side button");
        assert_eq!(frame(&[]), PressButton::Middle, "held across frames");
        assert_eq!(frame(&[(0x14b, false), (0x14c, true)]), PressButton::Secondary, "the upper side button");
        assert_eq!(frame(&[(0x14c, false)]), PressButton::Primary);
        assert_eq!(frame(&[(0x110, true)]), PressButton::Primary, "the tip is not a side button");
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
            let tool = registry.part(&tool_id).unwrap();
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

        let warm = registry.commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_000, 1_000_000_000).unwrap();
        let warm_batch = warm.batch.unwrap();
        assert_eq!(warm_batch.last().phase, PenPhase::Down);
        assert_eq!(registry.tools[&tool_id].hover_position(), None);
        assert_eq!(&*warm_batch.device().identity.name, "Wacom Intuos Pro");
        assert_eq!((warm_batch.device().identity.vendor, warm_batch.device().identity.product), (Some(0x056a), Some(0x0357)));
        assert_eq!(warm_batch.last().position, [240.0, 480.0]);
        let warm_device = Arc::clone(warm_batch.device());

        let (samples_emitted, allocs) = count_heap_allocs(|| {
            let mut emitted = 0usize;
            for step in 1..=64u32 {
                let tool = registry.part(&tool_id).unwrap();
                tool.logical_position = [120.0 + step as f32, 240.0 + step as f32 * 0.5];
                tool.pressure = 0.5 + (step as f32) * 0.005;
                tool.tilt_deg = [12.0, -8.0];
                tool.rotation_deg = step as f32;
                tool.pending_motion = true;

                let frame = registry
                    .commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_000 + step * 4, 1_000_000_000 + u64::from(step) * 4_000_000)
                    .unwrap();
                assert!(frame.button_serials.is_empty());
                let batch = frame.batch.unwrap();
                assert_eq!(batch.last().phase, PenPhase::Move);
                assert!(Arc::ptr_eq(batch.device(), &warm_device));
                emitted += 1;
            }

            {
                let tool = registry.part(&tool_id).unwrap();
                tool.pending_up = true;
                tool.pressure = 0.0;
            }
            let up = registry.commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_300, 1_300_000_000).unwrap();
            let up_batch = up.batch.unwrap();
            assert_eq!(up_batch.last().phase, PenPhase::Up);
            assert_eq!(registry.tools[&tool_id].hover_position(), Some(registry.tools[&tool_id].logical_position));
            assert!(Arc::ptr_eq(up_batch.device(), &warm_device));
            emitted += 1;

            for step in 1..=16u32 {
                let tool = registry.part(&tool_id).unwrap();
                tool.logical_position = [200.0 + step as f32, 260.0];
                tool.pending_motion = true;
                let hover = registry
                    .commit_frame(&tool_id, [0.0, 0.0], 2.0, 1_300 + step * 4, 1_300_000_000 + u64::from(step) * 4_000_000)
                    .unwrap();
                let batch = hover.batch.unwrap();
                assert_eq!(batch.last().phase, PenPhase::Hover);
                assert!(Arc::ptr_eq(batch.device(), &warm_device));
                emitted += 1;
            }
            emitted
        });

        assert_eq!(samples_emitted, 81);
        assert_eq!(allocs, 0);
    }

    #[test]
    fn fl3_tablet_samples_delivered_late_keep_their_event_times() {
        let (socket, _server) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let queue = conn.new_event_queue::<DummyWaylandState>();
        let tool_id = conn.display().sync(&queue.handle(), ()).id();
        let mut registry = TabletRegistry::default();
        registry.register_tool(tool_id.clone());
        let mut times = Vec::new();
        for step in 0..4u32 {
            let tool = registry.part(&tool_id).unwrap();
            tool.surface = TabletSurface::Toplevel;
            tool.pending_down = step == 0;
            tool.pending_motion = true;
            let delivered_together_ns = 5_012_400_000;
            let frame = registry.commit_frame(&tool_id, [0.0, 0.0], 1.0, 5_000 + step * 4, delivered_together_ns).unwrap();
            times.push(frame.batch.unwrap().last().time_ns);
        }
        assert_eq!(times, [5_000_999_999, 5_004_999_999, 5_008_999_999, 5_012_400_000]);
    }
}
