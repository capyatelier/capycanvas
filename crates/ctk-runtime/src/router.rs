use crate::state::{
    CompMsg, CompSender, DirectContact, GesturePhase, PopupSlot, RuntimeCore, ShellUiMsg,
    ShellUiSender,
};
use ctk::{ImeEvent, KeyPress, MouseButton, PointerPhase};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputTimestamp {
    ui_ns: u64,
    content_ns: u64,
}

impl InputTimestamp {
    pub const fn new(ui_ns: u64, content_ns: u64) -> Self {
        Self { ui_ns, content_ns }
    }

    pub const fn same(ns: u64) -> Self {
        Self {
            ui_ns: ns,
            content_ns: ns,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenToolKind {
    Pen,
    Eraser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenContactPhase {
    Hover,
    Down,
    Move,
    Up,
    Cancel,
}

impl PenContactPhase {
    const fn to_pointer_phase(self) -> Option<PointerPhase> {
        match self {
            Self::Down => Some(PointerPhase::Down),
            Self::Move => Some(PointerPhase::Move),
            Self::Up => Some(PointerPhase::Up),
            Self::Cancel => Some(PointerPhase::Cancel),
            Self::Hover => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PenDeviceDescriptor {
    pub device_id: u64,
    pub vendor_hex: Option<String>,
    pub product_hex: Option<String>,
    pub name: String,
    pub hardware_serial: u64,
    pub hardware_id_wacom: u64,
    pub indirect_pointer: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PenSample {
    pub device: Arc<PenDeviceDescriptor>,
    pub sequence: u64,
    pub timestamp_ns: u64,
    pub phase: PenContactPhase,
    pub position_physical: [f32; 2],
    pub pressure: f32,
    pub tilt_radians: [f32; 2],
    pub twist_radians: f32,
    pub distance: f32,
    pub tool: PenToolKind,
    pub has_tilt: bool,
    pub has_rotation: bool,
    pub buttons: Vec<(u32, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RoutedContentEvent {
    Pointer {
        id: u64,
        phase: PointerPhase,
        button: MouseButton,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    PointerHover(Option<([f32; 2], u64)>),
    Touch {
        id: u64,
        phase: PointerPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    Pinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
    },
    Pen(PenSample),
    ContentGeometry {
        logical_size: [u32; 2],
        scale: f64,
    },
    RequestClose,
}

pub trait ContentEventSink: Send + Sync + 'static {
    fn on_content_event(&self, event: RoutedContentEvent);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureTarget {
    Ui,
    Content,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RouterInput {
    PointerEnter {
        surface: Option<PopupSlot>,
        position_logical: [f32; 2],
    },
    PointerMove {
        position_logical: [f32; 2],
        scale: f32,
        time: InputTimestamp,
    },
    PointerLeave {
        time_ns: u64,
    },
    PointerButton {
        button: MouseButton,
        pressed: bool,
        scale: f32,
        time: InputTimestamp,
    },
    PopupPointerMotion {
        slot: PopupSlot,
        position_logical: [f32; 2],
    },
    PopupPointerClick {
        slot: PopupSlot,
        position_logical: [f32; 2],
        time_ns: u64,
    },
    Scroll {
        position_logical: Option<[f32; 2]>,
        delta_logical: [f32; 2],
        time_ns: u64,
    },
    Touch {
        slot: i32,
        surface: Option<PopupSlot>,
        phase: PointerPhase,
        position_logical: Option<[f32; 2]>,
        scale: f32,
        time: InputTimestamp,
    },
    TouchCancelAll {
        scale: f32,
        time: InputTimestamp,
    },
    Pinch {
        phase: GesturePhase,
        origin_logical: Option<[f32; 2]>,
        delta_logical: [f32; 2],
        scale_factor: f32,
        gesture_scale: Option<f32>,
        rotation_radians: f32,
    },
    Key {
        key: KeyPress,
        time_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        time_ns: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum RouterAction {
    DismissPopup(PopupSlot),
    ContentPointer {
        id: u64,
        phase: PointerPhase,
        button: MouseButton,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    ContentPointerHover(Option<([f32; 2], u64)>),
    ContentTouch {
        id: u64,
        phase: PointerPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    ContentPinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
    },
}

pub struct InputRouter {
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    ui_tx: ShellUiSender,
    pointer_surface: Option<PopupSlot>,
    pointer_logical: [f32; 2],
    pointer_capture: Option<CaptureTarget>,
    pointer_over_chrome: bool,
    touch_contacts: HashMap<i32, (u64, [f32; 2], CaptureTarget)>,
    next_touch_id: u64,
    pen_captured_by_ui: HashSet<u64>,
    pen_over_chrome: bool,
    pinch_scale: f32,
    menu_open: bool,
    tooltip_open: bool,
}

impl InputRouter {
    pub fn new(
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Self {
        Self {
            shared,
            comp_tx,
            ui_tx,
            pointer_surface: None,
            pointer_logical: [0.0, 0.0],
            pointer_capture: None,
            pointer_over_chrome: false,
            touch_contacts: HashMap::new(),
            next_touch_id: 1,
            pen_captured_by_ui: HashSet::new(),
            pen_over_chrome: false,
            pinch_scale: 1.0,
            menu_open: false,
            tooltip_open: false,
        }
    }

    pub fn pointer_logical(&self) -> [f32; 2] {
        self.pointer_logical
    }

    pub fn pointer_surface(&self) -> Option<PopupSlot> {
        self.pointer_surface
    }

    pub fn has_pointer_capture(&self) -> bool {
        self.pointer_capture.is_some()
    }

    pub fn pointer_captured_by_ui(&self) -> bool {
        self.pointer_capture == Some(CaptureTarget::Ui)
    }

    pub fn hits_ui(&self, pos: [f32; 2]) -> bool {
        self.shared.ui.hit_regions.load().opaque_at(pos)
    }

    pub fn capture_pen_for_ui(&mut self, tool_id: u64) {
        self.pen_captured_by_ui.insert(tool_id);
    }

    pub fn try_secondary_click(
        &mut self,
        position_logical: Option<[f32; 2]>,
        input_ns: u64,
        mut emit: impl FnMut(RouterAction),
    ) -> bool {
        let pos = position_logical.unwrap_or(self.pointer_logical);
        if !self.hits_ui(pos) {
            return false;
        }
        if self.menu_open {
            self.dismiss_popup(PopupSlot::Menu, &mut emit);
        }
        self.note_ui_input(input_ns);
        self.ui_tx.send(ShellUiMsg::PointerSecondary {
            position_logical: pos,
            input_ns,
        });
        true
    }

    pub fn cancel_ui_captures(&mut self, input_ns: u64) -> (Vec<i32>, Vec<u64>) {
        if self.pointer_capture == Some(CaptureTarget::Ui) {
            self.pointer_capture = None;
            self.deliver_ui_pointer(
                PointerPhase::Cancel,
                MouseButton::Primary,
                self.pointer_logical,
                input_ns,
            );
        }
        let ui_touch_slots: Vec<i32> = self
            .touch_contacts
            .iter()
            .filter_map(|(&slot, &(_, _, target))| (target == CaptureTarget::Ui).then_some(slot))
            .collect();
        for &slot in &ui_touch_slots {
            if let Some((contact_id, pos, _)) = self.touch_contacts.remove(&slot) {
                self.clear_direct_gesture(Some(DirectContact::Touch(contact_id)));
                let input_seq = self.shared.shell.alloc_input_seq();
                self.ui_tx.send(ShellUiMsg::Touch {
                    id: contact_id,
                    phase: PointerPhase::Cancel,
                    position_logical: pos,
                    input_ns,
                    input_seq,
                });
            }
        }
        let pen_tools: Vec<u64> = self.pen_captured_by_ui.drain().collect();
        for _ in &pen_tools {
            self.deliver_ui_pointer(
                PointerPhase::Cancel,
                MouseButton::Primary,
                self.pointer_logical,
                input_ns,
            );
        }
        (ui_touch_slots, pen_tools)
    }

    pub fn set_popup_open(&mut self, slot: PopupSlot, open: bool) {
        match slot {
            PopupSlot::Menu => self.menu_open = open,
            PopupSlot::Tooltip => self.tooltip_open = open,
        }
        if !open && self.pointer_surface == Some(slot) {
            self.pointer_surface = None;
        }
    }

    pub fn note_ui_input(&self, input_ns: u64) {
        self.shared
            .telemetry
            .newest_ui_input_ns
            .store(input_ns, Ordering::Release);
    }

    fn forward_direct_gesture(
        &self,
        contact: DirectContact,
        pos: [f32; 2],
        input_ns: u64,
        input_seq: u64,
    ) {
        let guard = self.shared.ui.direct_gesture.load();
        if let Some(gesture) = guard.as_ref()
            && let Some((scene_seq, updates)) = gesture.evaluate(contact, pos)
        {
            for (id, offset) in updates {
                let _ = self.comp_tx.send(CompMsg::LocalTransform {
                    scene_seq,
                    id,
                    offset,
                    input_ns,
                    input_seq,
                });
            }
        }
    }

    fn clear_direct_gesture(&self, contact: Option<DirectContact>) {
        let guard = self.shared.ui.direct_gesture.load();
        let matches = match (guard.as_ref(), contact) {
            (Some(_), None) => true,
            (Some(g), Some(c)) => g.contact == c,
            (None, _) => false,
        };
        if matches {
            self.shared.ui.direct_gesture.store(Arc::new(None));
        }
    }

    fn dismiss_popup(&mut self, slot: PopupSlot, emit: &mut impl FnMut(RouterAction)) {
        self.set_popup_open(slot, false);
        self.ui_tx.send(ShellUiMsg::PopupDismissed { slot });
        emit(RouterAction::DismissPopup(slot));
    }

    fn deliver_ui_pointer(
        &self,
        phase: PointerPhase,
        button: MouseButton,
        position_logical: [f32; 2],
        input_ns: u64,
    ) {
        self.note_ui_input(input_ns);
        let input_seq = self.shared.shell.alloc_input_seq();
        match phase {
            PointerPhase::Move => {
                self.forward_direct_gesture(
                    DirectContact::Pointer,
                    position_logical,
                    input_ns,
                    input_seq,
                );
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                self.clear_direct_gesture(Some(DirectContact::Pointer));
            }
            PointerPhase::Down => {}
        }
        self.ui_tx.send(ShellUiMsg::Pointer {
            phase,
            button,
            position_logical,
            input_ns,
            input_seq,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_touch(
        &self,
        target: CaptureTarget,
        id: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        scale: f32,
        time: InputTimestamp,
        emit: &mut impl FnMut(RouterAction),
    ) {
        match target {
            CaptureTarget::Ui => {
                self.note_ui_input(time.ui_ns);
                let input_seq = self.shared.shell.alloc_input_seq();
                match phase {
                    PointerPhase::Move => self.forward_direct_gesture(
                        DirectContact::Touch(id),
                        position_logical,
                        time.ui_ns,
                        input_seq,
                    ),
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                        self.clear_direct_gesture(Some(DirectContact::Touch(id)));
                    }
                    PointerPhase::Down => {}
                }
                self.ui_tx.send(ShellUiMsg::Touch {
                    id,
                    phase,
                    position_logical,
                    input_ns: time.ui_ns,
                    input_seq,
                });
            }
            CaptureTarget::Content => emit(RouterAction::ContentTouch {
                id,
                phase,
                position_physical: [position_logical[0] * scale, position_logical[1] * scale],
                time_ns: time.content_ns,
            }),
        }
    }

    pub fn handle(&mut self, input: RouterInput, mut emit: impl FnMut(RouterAction)) {
        match input {
            RouterInput::PointerEnter {
                surface,
                position_logical,
            } => {
                self.pointer_surface = surface;
                self.pointer_logical = position_logical;
                if let Some(slot) = surface {
                    self.ui_tx.send(ShellUiMsg::PopupPointerMotion {
                        slot,
                        position_logical,
                    });
                } else {
                    *self.shared.telemetry.observed_pointer.lock().unwrap() =
                        Some(position_logical);
                }
            }
            RouterInput::PointerMove {
                position_logical,
                scale,
                time,
            } => {
                self.pointer_logical = position_logical;
                if let Some(slot) = self.pointer_surface {
                    self.ui_tx.send(ShellUiMsg::PopupPointerMotion {
                        slot,
                        position_logical,
                    });
                    return;
                }
                *self.shared.telemetry.observed_pointer.lock().unwrap() = Some(position_logical);
                match self.pointer_capture {
                    Some(CaptureTarget::Ui) => {
                        self.deliver_ui_pointer(
                            PointerPhase::Move,
                            MouseButton::Primary,
                            position_logical,
                            time.ui_ns,
                        );
                    }
                    Some(CaptureTarget::Content) => emit(RouterAction::ContentPointer {
                        id: 1,
                        phase: PointerPhase::Move,
                        button: MouseButton::Primary,
                        position_physical: [
                            position_logical[0] * scale,
                            position_logical[1] * scale,
                        ],
                        time_ns: time.content_ns,
                    }),
                    None if self.hits_ui(position_logical) => {
                        self.pointer_over_chrome = true;
                        self.note_ui_input(time.ui_ns);
                        self.ui_tx.send(ShellUiMsg::PointerHover {
                            position_logical: Some(position_logical),
                            input_ns: time.ui_ns,
                        });
                    }
                    None => {
                        if self.pointer_over_chrome || self.tooltip_open {
                            self.pointer_over_chrome = false;
                            self.ui_tx.send(ShellUiMsg::PointerHover {
                                position_logical: None,
                                input_ns: time.ui_ns,
                            });
                        }
                        emit(RouterAction::ContentPointerHover(Some((
                            [position_logical[0] * scale, position_logical[1] * scale],
                            time.content_ns,
                        ))));
                    }
                }
            }
            RouterInput::PointerLeave { time_ns } => {
                self.pointer_over_chrome = false;
                if self.pointer_surface.take().is_none() {
                    self.ui_tx.send(ShellUiMsg::PointerHover {
                        position_logical: None,
                        input_ns: time_ns,
                    });
                    emit(RouterAction::ContentPointerHover(None));
                }
            }
            RouterInput::PointerButton {
                button,
                pressed,
                scale,
                time,
            } => {
                if let Some(slot) = self.pointer_surface {
                    if pressed && button == MouseButton::Primary {
                        self.note_ui_input(time.ui_ns);
                        self.ui_tx.send(ShellUiMsg::PopupPointerClick {
                            slot,
                            position_logical: self.pointer_logical,
                            input_ns: time.ui_ns,
                        });
                    }
                    return;
                }
                if pressed && self.menu_open {
                    self.dismiss_popup(PopupSlot::Menu, &mut emit);
                }
                let pos = self.pointer_logical;
                let target = if pressed {
                    let target = if self.hits_ui(pos) {
                        CaptureTarget::Ui
                    } else {
                        CaptureTarget::Content
                    };
                    self.pointer_capture = Some(target);
                    target
                } else {
                    let Some(target) = self.pointer_capture.take() else {
                        return;
                    };
                    target
                };
                let phase = if pressed {
                    PointerPhase::Down
                } else {
                    PointerPhase::Up
                };
                match target {
                    CaptureTarget::Ui => self.deliver_ui_pointer(phase, button, pos, time.ui_ns),
                    CaptureTarget::Content => emit(RouterAction::ContentPointer {
                        id: 1,
                        phase,
                        button,
                        position_physical: [pos[0] * scale, pos[1] * scale],
                        time_ns: time.content_ns,
                    }),
                }
            }
            RouterInput::PopupPointerMotion {
                slot,
                position_logical,
            } => {
                self.ui_tx.send(ShellUiMsg::PopupPointerMotion {
                    slot,
                    position_logical,
                });
            }
            RouterInput::PopupPointerClick {
                slot,
                position_logical,
                time_ns,
            } => {
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::PopupPointerClick {
                    slot,
                    position_logical,
                    input_ns: time_ns,
                });
            }
            RouterInput::Scroll {
                position_logical,
                delta_logical,
                time_ns,
            } => {
                let pos = position_logical.unwrap_or(self.pointer_logical);
                if !self.hits_ui(pos)
                    || (delta_logical[0].abs() <= 1e-4 && delta_logical[1].abs() <= 1e-4)
                {
                    return;
                }
                self.note_ui_input(time_ns);
                let input_seq = self.shared.shell.alloc_input_seq();
                if delta_logical[1].abs() > 1e-4 {
                    let direct = self
                        .shared
                        .ui
                        .direct_scrolls
                        .lock()
                        .unwrap()
                        .apply_axis(pos, delta_logical[1], input_seq);
                    if let Some((scene_seq, key, id, offset)) = direct {
                        let _ = self.comp_tx.send(CompMsg::CancelScrollFling(key));
                        let _ = self.comp_tx.send(CompMsg::LocalTransform {
                            scene_seq,
                            id,
                            offset,
                            input_ns: time_ns,
                            input_seq,
                        });
                    }
                }
                self.ui_tx.send(ShellUiMsg::Scroll {
                    position_logical: pos,
                    delta_logical,
                    input_ns: time_ns,
                    input_seq,
                });
            }
            RouterInput::Touch {
                slot,
                surface,
                phase,
                position_logical,
                scale,
                time,
            } => match phase {
                PointerPhase::Down => {
                    let pos = position_logical.unwrap_or([0.0, 0.0]);
                    if surface == Some(PopupSlot::Menu) {
                        self.note_ui_input(time.ui_ns);
                        self.ui_tx.send(ShellUiMsg::PopupPointerClick {
                            slot: PopupSlot::Menu,
                            position_logical: pos,
                            input_ns: time.ui_ns,
                        });
                        return;
                    }
                    if self.menu_open {
                        self.dismiss_popup(PopupSlot::Menu, &mut emit);
                    }
                    let target = if self.hits_ui(pos) {
                        CaptureTarget::Ui
                    } else {
                        CaptureTarget::Content
                    };
                    let contact_id = self.next_touch_id;
                    self.next_touch_id += 1;
                    if let Some((stale_id, stale_pos, stale_target)) =
                        self.touch_contacts.insert(slot, (contact_id, pos, target))
                    {
                        self.deliver_touch(
                            stale_target,
                            stale_id,
                            PointerPhase::Cancel,
                            stale_pos,
                            scale,
                            time,
                            &mut emit,
                        );
                    }
                    self.deliver_touch(
                        target,
                        contact_id,
                        PointerPhase::Down,
                        pos,
                        scale,
                        time,
                        &mut emit,
                    );
                }
                PointerPhase::Move => {
                    let Some(pos) = position_logical else { return };
                    let Some((contact_id, stored_pos, target)) = self.touch_contacts.get_mut(&slot)
                    else {
                        return;
                    };
                    *stored_pos = pos;
                    let (id, target) = (*contact_id, *target);
                    self.deliver_touch(
                        target,
                        id,
                        PointerPhase::Move,
                        pos,
                        scale,
                        time,
                        &mut emit,
                    );
                }
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                    let Some((contact_id, last_pos, target)) = self.touch_contacts.remove(&slot)
                    else {
                        return;
                    };
                    let pos = match position_logical {
                        Some(p) if p[0].is_finite() && p[1].is_finite() => p,
                        _ => last_pos,
                    };
                    self.deliver_touch(target, contact_id, phase, pos, scale, time, &mut emit);
                }
            },
            RouterInput::TouchCancelAll { scale, time } => {
                self.clear_direct_gesture(None);
                let drained: Vec<_> = self.touch_contacts.drain().collect();
                for (_, (contact_id, pos, target)) in drained {
                    self.deliver_touch(
                        target,
                        contact_id,
                        PointerPhase::Cancel,
                        pos,
                        scale,
                        time,
                        &mut emit,
                    );
                }
            }
            RouterInput::Pinch {
                phase,
                origin_logical,
                delta_logical,
                scale_factor,
                gesture_scale,
                rotation_radians,
            } => {
                let orig = match phase {
                    GesturePhase::End => origin_logical.unwrap_or([0.0, 0.0]),
                    GesturePhase::Begin | GesturePhase::Update => {
                        origin_logical.unwrap_or(self.pointer_logical)
                    }
                };
                let scale = match phase {
                    GesturePhase::Begin => {
                        self.pinch_scale = gesture_scale.unwrap_or(1.0);
                        self.pinch_scale
                    }
                    GesturePhase::Update => {
                        self.pinch_scale = gesture_scale.unwrap_or(self.pinch_scale);
                        self.pinch_scale
                    }
                    GesturePhase::End => gesture_scale.unwrap_or(self.pinch_scale),
                };
                emit(RouterAction::ContentPinch {
                    phase,
                    origin_physical: [orig[0] * scale_factor, orig[1] * scale_factor],
                    delta_physical: [
                        delta_logical[0] * scale_factor,
                        delta_logical[1] * scale_factor,
                    ],
                    scale,
                    rotation: rotation_radians,
                });
            }
            RouterInput::Key { key, time_ns } => {
                if key.keysym == ctk::text_edit::KEYSYM_ESCAPE
                    && (self.menu_open || self.tooltip_open)
                {
                    let slot = if self.menu_open {
                        PopupSlot::Menu
                    } else {
                        PopupSlot::Tooltip
                    };
                    self.dismiss_popup(slot, &mut emit);
                    return;
                }
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::Key {
                    key,
                    input_ns: time_ns,
                });
            }
            RouterInput::Ime { ime, time_ns } => {
                self.note_ui_input(time_ns);
                self.ui_tx.send(ShellUiMsg::Ime {
                    ime,
                    input_ns: time_ns,
                });
            }
        }
    }

    pub fn route_pen(
        &mut self,
        tool_id: u64,
        phase: PenContactPhase,
        position_logical: [f32; 2],
        input_ns: u64,
        mut emit: impl FnMut(RouterAction),
    ) -> bool {
        if phase == PenContactPhase::Down && self.menu_open {
            self.dismiss_popup(PopupSlot::Menu, &mut emit);
        }
        let hits_ui = matches!(phase, PenContactPhase::Down | PenContactPhase::Hover)
            && self.hits_ui(position_logical);
        let deliver_to_content = match phase {
            PenContactPhase::Down => {
                if hits_ui {
                    self.pen_captured_by_ui.insert(tool_id);
                    false
                } else {
                    self.pen_captured_by_ui.remove(&tool_id);
                    true
                }
            }
            PenContactPhase::Move => !self.pen_captured_by_ui.contains(&tool_id),
            PenContactPhase::Up | PenContactPhase::Cancel => {
                !self.pen_captured_by_ui.remove(&tool_id)
            }
            PenContactPhase::Hover => !self.pen_captured_by_ui.contains(&tool_id) && !hits_ui,
        };
        if deliver_to_content {
            if self.pen_over_chrome {
                self.pen_over_chrome = false;
                self.ui_tx.send(ShellUiMsg::PointerHover {
                    position_logical: None,
                    input_ns,
                });
            }
            return true;
        }
        match phase.to_pointer_phase() {
            Some(contact_phase) => {
                if contact_phase == PointerPhase::Cancel {
                    self.pen_over_chrome = false;
                }
                self.deliver_ui_pointer(
                    contact_phase,
                    MouseButton::Primary,
                    position_logical,
                    input_ns,
                );
            }
            None => {
                if hits_ui {
                    self.pen_over_chrome = true;
                    self.ui_tx.send(ShellUiMsg::PointerHover {
                        position_logical: Some(position_logical),
                        input_ns,
                    });
                }
                emit(RouterAction::ContentPointerHover(None));
            }
        }
        false
    }

    pub fn pen_leave(&mut self, tool_id: u64, input_ns: u64, mut emit: impl FnMut(RouterAction)) {
        if self.pen_captured_by_ui.remove(&tool_id) {
            self.clear_direct_gesture(Some(DirectContact::Pointer));
        }
        if self.pen_over_chrome {
            self.pen_over_chrome = false;
            self.ui_tx.send(ShellUiMsg::PointerHover {
                position_logical: None,
                input_ns,
            });
        }
        emit(RouterAction::ContentPointerHover(None));
    }

    pub fn pen_removed(&mut self, tool_id: u64) {
        if self.pen_captured_by_ui.remove(&tool_id) {
            self.clear_direct_gesture(Some(DirectContact::Pointer));
        }
    }
}

pub fn dispatch_content_action(
    sink: Option<&Arc<dyn ContentEventSink>>,
    action: RouterAction,
) -> Option<PopupSlot> {
    let event = match action {
        RouterAction::DismissPopup(slot) => return Some(slot),
        RouterAction::ContentPointer {
            id,
            phase,
            button,
            position_physical,
            time_ns,
        } => RoutedContentEvent::Pointer {
            id,
            phase,
            button,
            position_physical,
            time_ns,
        },
        RouterAction::ContentPointerHover(hover) => RoutedContentEvent::PointerHover(hover),
        RouterAction::ContentTouch {
            id,
            phase,
            position_physical,
            time_ns,
        } => RoutedContentEvent::Touch {
            id,
            phase,
            position_physical,
            time_ns,
        },
        RouterAction::ContentPinch {
            phase,
            origin_physical,
            delta_physical,
            scale,
            rotation,
        } => RoutedContentEvent::Pinch {
            phase,
            origin_physical,
            delta_physical,
            scale,
            rotation,
        },
    };
    if let Some(sink) = sink {
        sink.on_content_event(event);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::LoopWaker;
    use crate::state::DirectGestureState;
    use ctk::{DirectGestureBinding, DirectScrollTarget, KeyModifiers, ScrollAreaKey};
    use ctk_scene::{HitRegionBuilder, Rect, TransformId, TransformTree};
    use std::sync::mpsc;

    struct NoopWaker;
    impl LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _deadline_ns: Option<u64>) {}
    }

    struct RouterFixture {
        shared: Arc<RuntimeCore>,
        router: InputRouter,
        comp_rx: mpsc::Receiver<CompMsg>,
        ui_rx: mpsc::Receiver<ShellUiMsg>,
    }

    impl RouterFixture {
        fn new() -> Self {
            let shared = Arc::new(RuntimeCore::default());
            let mut hit_builder = HitRegionBuilder::new();
            hit_builder.push(Rect::new(0.0, 0.0, 300.0, 900.0), true, None);
            shared.ui.hit_regions.store(Arc::new(hit_builder.build()));
            let (comp_tx, comp_rx) = mpsc::channel();
            let (ui_tx, ui_rx) = mpsc::channel();
            let comp_sender = CompSender::new(comp_tx, Arc::new(NoopWaker));
            let router =
                InputRouter::new(shared.clone(), comp_sender, ShellUiSender::from_channel(ui_tx));
            Self {
                shared,
                router,
                comp_rx,
                ui_rx,
            }
        }

        fn send(&mut self, input: RouterInput) -> Vec<RouterAction> {
            let mut actions = Vec::new();
            self.router.handle(input, |a| actions.push(a));
            actions
        }

        fn pen(
            &mut self,
            tool: u64,
            phase: PenContactPhase,
            pos: [f32; 2],
            ns: u64,
        ) -> (bool, Vec<RouterAction>) {
            let mut actions = Vec::new();
            let to_content = self.router.route_pen(tool, phase, pos, ns, |a| actions.push(a));
            (to_content, actions)
        }
    }

    #[test]
    fn pointer_touch_and_pen_preserve_capture_across_boundaries_and_release() {
        let mut f = RouterFixture::new();

        assert!(
            f.send(RouterInput::PointerMove {
                position_logical: [100.0, 100.0],
                scale: 2.0,
                time: InputTimestamp::same(10),
            })
            .is_empty()
        );
        assert_eq!(
            *f.shared.telemetry.observed_pointer.lock().unwrap(),
            Some([100.0, 100.0])
        );
        assert_eq!(
            f.shared.telemetry.newest_ui_input_ns.load(Ordering::Acquire),
            10
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: Some([100.0, 100.0]),
                input_ns: 10
            }
        ));

        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: true,
                scale: 2.0,
                time: InputTimestamp::same(20),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                ..
            }
        ));

        assert!(
            f.send(RouterInput::PointerMove {
                position_logical: [500.0, 400.0],
                scale: 2.0,
                time: InputTimestamp::same(30),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                position_logical: [500.0, 400.0],
                ..
            }
        ));

        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: false,
                scale: 2.0,
                time: InputTimestamp::same(40),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Up,
                ..
            }
        ));

        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 2.0,
            time: InputTimestamp::new(50, 55),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Down,
                button: MouseButton::Primary,
                position_physical: [1000.0, 800.0],
                time_ns: 55,
            }]
        );
        let actions = f.send(RouterInput::PointerMove {
            position_logical: [40.0, 40.0],
            scale: 2.0,
            time: InputTimestamp::new(60, 65),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Move,
                button: MouseButton::Primary,
                position_physical: [80.0, 80.0],
                time_ns: 65,
            }]
        );
        assert!(f.ui_rx.try_recv().is_err());
        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 2.0,
            time: InputTimestamp::new(70, 75),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointer {
                id: 1,
                phase: PointerPhase::Up,
                button: MouseButton::Primary,
                position_physical: [80.0, 80.0],
                time_ns: 75,
            }]
        );

        let leave = f.send(RouterInput::PointerLeave { time_ns: 80 });
        assert_eq!(leave, vec![RouterAction::ContentPointerHover(None)]);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: None,
                input_ns: 80
            }
        ));

        assert!(
            f.send(RouterInput::Touch {
                slot: 0,
                surface: None,
                phase: PointerPhase::Down,
                position_logical: Some([50.0, 50.0]),
                scale: 1.0,
                time: InputTimestamp::same(100),
            })
            .is_empty()
        );
        let ui_touch_id = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Touch {
                id,
                phase: PointerPhase::Down,
                ..
            } => id,
            _ => panic!("expected ShellUiMsg::Touch Down"),
        };
        let content_down = f.send(RouterInput::Touch {
            slot: 1,
            surface: None,
            phase: PointerPhase::Down,
            position_logical: Some([500.0, 500.0]),
            scale: 1.5,
            time: InputTimestamp::same(105),
        });
        let content_touch_id = match content_down.as_slice() {
            [RouterAction::ContentTouch {
                id,
                phase: PointerPhase::Down,
                position_physical,
                ..
            }] => {
                assert_eq!(*position_physical, [750.0, 750.0]);
                *id
            }
            other => panic!("unexpected actions: {other:?}"),
        };

        assert!(
            f.send(RouterInput::Touch {
                slot: 0,
                surface: None,
                phase: PointerPhase::Move,
                position_logical: Some([600.0, 600.0]),
                scale: 1.0,
                time: InputTimestamp::same(110),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Touch {
                id,
                phase: PointerPhase::Move,
                position_logical: [600.0, 600.0],
                ..
            } if id == ui_touch_id
        ));

        let cancelled = f.send(RouterInput::TouchCancelAll {
            scale: 1.5,
            time: InputTimestamp::same(120),
        });
        assert_eq!(
            cancelled,
            vec![RouterAction::ContentTouch {
                id: content_touch_id,
                phase: PointerPhase::Cancel,
                position_physical: [750.0, 750.0],
                time_ns: 120,
            }]
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Touch {
                id,
                phase: PointerPhase::Cancel,
                position_logical: [600.0, 600.0],
                ..
            } if id == ui_touch_id
        ));

        assert_eq!(f.pen(2, PenContactPhase::Down, [500.0, 500.0], 200), (true, vec![]));
        assert_eq!(f.pen(2, PenContactPhase::Move, [50.0, 50.0], 205), (true, vec![]));
        assert_eq!(f.pen(2, PenContactPhase::Up, [50.0, 50.0], 210), (true, vec![]));
        assert!(f.ui_rx.try_recv().is_err());

        assert_eq!(f.pen(2, PenContactPhase::Down, [50.0, 50.0], 220), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                ..
            }
        ));
        assert_eq!(
            f.pen(2, PenContactPhase::Hover, [500.0, 500.0], 222),
            (false, vec![RouterAction::ContentPointerHover(None)])
        );
        assert_eq!(f.pen(2, PenContactPhase::Move, [500.0, 500.0], 225), (false, vec![]));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                position_logical: [500.0, 500.0],
                ..
            }
        ));
        let mut leave_actions = Vec::new();
        f.router.pen_leave(2, 228, |a| leave_actions.push(a));
        assert_eq!(leave_actions, vec![RouterAction::ContentPointerHover(None)]);
        assert_eq!(f.pen(2, PenContactPhase::Hover, [500.0, 500.0], 230), (true, vec![]));
        assert_eq!(
            f.pen(2, PenContactPhase::Hover, [50.0, 50.0], 235),
            (false, vec![RouterAction::ContentPointerHover(None)])
        );
    }

    #[test]
    fn direct_gesture_and_direct_scroll_emit_compositor_transforms_with_monotonic_seq() {
        let mut f = RouterFixture::new();

        f.send(RouterInput::PointerMove {
            position_logical: [100.0, 200.0],
            scale: 1.0,
            time: InputTimestamp::same(10),
        });
        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            time: InputTimestamp::same(20),
        });
        while f.ui_rx.try_recv().is_ok() {}

        let mut t = TransformTree::new();
        let tx3 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx19 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx21 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);

        f.shared.ui.direct_gesture.store(Arc::new(Some(DirectGestureState {
            scene_seq: 7,
            contact: DirectContact::Pointer,
            binding: DirectGestureBinding::Translate {
                transforms: vec![tx3],
                origin: [100.0, 200.0],
                base_offset: [0.0, 0.0],
                axis_mask: [1.0, 0.0],
                clamp_min: [-80.0, 0.0],
                clamp_max: [80.0, 0.0],
            },
        })));

        f.send(RouterInput::PointerMove {
            position_logical: [140.0, 200.0],
            scale: 1.0,
            time: InputTimestamp::same(30),
        });
        let seq1 = match f.comp_rx.try_recv().unwrap() {
            CompMsg::LocalTransform {
                scene_seq,
                id,
                offset,
                input_ns,
                input_seq,
            } => {
                assert_eq!((scene_seq, id, offset, input_ns), (7, tx3, [40.0, 0.0], 30));
                input_seq
            }
            _ => panic!("expected LocalTransform for direct gesture"),
        };
        let ui_seq1 = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Pointer {
                phase: PointerPhase::Move,
                input_seq,
                ..
            } => input_seq,
            _ => panic!("expected ShellUiMsg::Pointer Move"),
        };
        assert_eq!(seq1, ui_seq1);

        f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: false,
            scale: 1.0,
            time: InputTimestamp::same(40),
        });
        assert!(f.shared.ui.direct_gesture.load().is_none());
        let _ = f.ui_rx.try_recv();

        f.shared.ui.direct_scrolls.lock().unwrap().update(
            8,
            vec![DirectScrollTarget {
                key: ScrollAreaKey(4),
                transform_id: tx19,
                viewport_rect: Rect::new(0.0, 0.0, 300.0, 900.0),
                offset_y: 10.0,
                max_scroll_y: 200.0,
            }],
        );
        f.send(RouterInput::Scroll {
            position_logical: Some([120.0, 200.0]),
            delta_logical: [0.0, 25.0],
            time_ns: 50,
        });
        assert!(matches!(
            f.comp_rx.try_recv().unwrap(),
            CompMsg::CancelScrollFling(ScrollAreaKey(4))
        ));
        let seq2 = match f.comp_rx.try_recv().unwrap() {
            CompMsg::LocalTransform {
                scene_seq,
                id,
                offset,
                input_ns,
                input_seq,
            } => {
                assert_eq!((scene_seq, id, offset, input_ns), (8, tx19, [0.0, -35.0], 50));
                input_seq
            }
            _ => panic!("expected LocalTransform for direct scroll"),
        };
        assert!(seq2 > seq1);
        let ui_seq2 = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Scroll { input_seq, .. } => input_seq,
            _ => panic!("expected ShellUiMsg::Scroll"),
        };
        assert_eq!(seq2, ui_seq2);

        f.send(RouterInput::Touch {
            slot: 3,
            surface: None,
            phase: PointerPhase::Down,
            position_logical: Some([100.0, 200.0]),
            scale: 1.0,
            time: InputTimestamp::same(60),
        });
        let touch_id = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Touch {
                id,
                phase: PointerPhase::Down,
                ..
            } => id,
            _ => panic!("expected ShellUiMsg::Touch Down"),
        };
        f.shared.ui.direct_gesture.store(Arc::new(Some(DirectGestureState {
            scene_seq: 9,
            contact: DirectContact::Touch(touch_id),
            binding: DirectGestureBinding::Translate {
                transforms: vec![tx21],
                origin: [100.0, 200.0],
                base_offset: [0.0, 0.0],
                axis_mask: [0.0, 1.0],
                clamp_min: [0.0, -60.0],
                clamp_max: [0.0, 60.0],
            },
        })));
        f.send(RouterInput::Touch {
            slot: 3,
            surface: None,
            phase: PointerPhase::Move,
            position_logical: Some([100.0, 230.0]),
            scale: 1.0,
            time: InputTimestamp::same(70),
        });
        let seq3 = match f.comp_rx.try_recv().unwrap() {
            CompMsg::LocalTransform {
                scene_seq,
                id,
                offset,
                input_ns,
                input_seq,
            } => {
                assert_eq!((scene_seq, id, offset, input_ns), (9, tx21, [0.0, 30.0], 70));
                input_seq
            }
            _ => panic!("expected LocalTransform for touch direct gesture"),
        };
        assert!(seq3 > seq2);
        let ui_seq3 = match f.ui_rx.try_recv().unwrap() {
            ShellUiMsg::Touch {
                id,
                phase: PointerPhase::Move,
                input_seq,
                ..
            } if id == touch_id => input_seq,
            _ => panic!("expected ShellUiMsg::Touch Move"),
        };
        assert_eq!(seq3, ui_seq3);
        f.send(RouterInput::Touch {
            slot: 3,
            surface: None,
            phase: PointerPhase::Up,
            position_logical: None,
            scale: 1.0,
            time: InputTimestamp::same(80),
        });
        assert!(f.shared.ui.direct_gesture.load().is_none());
    }

    #[test]
    fn popup_dismiss_on_escape_and_outside_press_and_tooltip_hover_suppression() {
        let mut f = RouterFixture::new();

        f.router.set_popup_open(PopupSlot::Tooltip, true);
        let actions = f.send(RouterInput::PointerMove {
            position_logical: [500.0, 300.0],
            scale: 1.0,
            time: InputTimestamp::same(10),
        });
        assert_eq!(
            actions,
            vec![RouterAction::ContentPointerHover(Some(([500.0, 300.0], 10)))]
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PointerHover {
                position_logical: None,
                input_ns: 10
            }
        ));

        let esc = KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        };
        let actions = f.send(RouterInput::Key {
            key: esc.clone(),
            time_ns: 20,
        });
        assert_eq!(actions, vec![RouterAction::DismissPopup(PopupSlot::Tooltip)]);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PopupDismissed {
                slot: PopupSlot::Tooltip
            }
        ));
        assert!(f.ui_rx.try_recv().is_err());

        f.router.set_popup_open(PopupSlot::Menu, true);
        f.router.set_popup_open(PopupSlot::Tooltip, true);
        let actions = f.send(RouterInput::Key {
            key: esc,
            time_ns: 30,
        });
        assert_eq!(actions, vec![RouterAction::DismissPopup(PopupSlot::Menu)]);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PopupDismissed {
                slot: PopupSlot::Menu
            }
        ));

        f.router.set_popup_open(PopupSlot::Menu, true);
        f.send(RouterInput::PointerEnter {
            surface: Some(PopupSlot::Menu),
            position_logical: [40.0, 20.0],
        });
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PopupPointerMotion {
                slot: PopupSlot::Menu,
                position_logical: [40.0, 20.0]
            }
        ));
        assert!(
            f.send(RouterInput::PointerButton {
                button: MouseButton::Primary,
                pressed: true,
                scale: 1.0,
                time: InputTimestamp::same(35),
            })
            .is_empty()
        );
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PopupPointerClick {
                slot: PopupSlot::Menu,
                position_logical: [40.0, 20.0],
                input_ns: 35
            }
        ));

        f.send(RouterInput::PointerEnter {
            surface: None,
            position_logical: [50.0, 50.0],
        });
        let actions = f.send(RouterInput::PointerButton {
            button: MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            time: InputTimestamp::same(50),
        });
        assert_eq!(actions, vec![RouterAction::DismissPopup(PopupSlot::Menu)]);
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::PopupDismissed {
                slot: PopupSlot::Menu
            }
        ));
        assert!(matches!(
            f.ui_rx.try_recv().unwrap(),
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                position_logical: [50.0, 50.0],
                ..
            }
        ));
    }

    #[test]
    fn pen_stroke_over_canvas_emits_zero_ui_messages_even_across_chrome() {
        let mut f = RouterFixture::new();
        let (down_to_content, down_actions) = f.pen(7, PenContactPhase::Down, [600.0, 400.0], 1);
        assert!(down_to_content && down_actions.is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.comp_rx.try_recv().is_err());

        for i in 0..500u64 {
            let x = if i % 2 == 0 { 600.0 + (i % 100) as f32 } else { 100.0 };
            let (move_to_content, move_actions) =
                f.pen(7, PenContactPhase::Move, [x, 400.0], 10 + i);
            assert!(move_to_content && move_actions.is_empty());
        }
        let (up_to_content, up_actions) = f.pen(7, PenContactPhase::Up, [100.0, 400.0], 1000);
        assert!(up_to_content && up_actions.is_empty());
        assert!(f.ui_rx.try_recv().is_err());
        assert!(f.comp_rx.try_recv().is_err());
    }
}
