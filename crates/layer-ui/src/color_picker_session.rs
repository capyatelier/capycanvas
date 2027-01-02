//! Shared color-picking ownership, reversible previews and tool restoration.
use super::*;
use layer_core::Point;
use layer_render::{ColorPickerOverlay, ColorSampleSource};

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn picker_cancel_action(&self, action: &UiAction) -> bool {
        self.eyedropper.picking.previous.is_some()
            && match action {
                UiAction::Invoke { command } => {
                    *command != CommandId::Eyedropper && CommandId::TOOLS.contains(command)
                }
                UiAction::Layer {
                    action: LayerAction::Tool { tool },
                } => !tool.picks_color(),
                UiAction::SelectBrush { .. }
                | UiAction::SelectToolGroup { .. }
                | UiAction::SelectBrushSet { .. }
                | UiAction::SelectLibrarySet { .. }
                | UiAction::CycleTool { .. } => true,
                _ => false,
            }
    }

    pub(super) fn picker_layer_available(&self) -> bool {
        let doc = self.engine.document();
        matches!(doc.working.target, Some(layer_core::authored::SourceTarget::Paint(_)))
            && doc.working.occurrence.is_some_and(|h| !doc.is_locked(h)
                && doc.scene().paint_source(h).is_some_and(|p| p.base.is_none()))
    }

    pub(crate) fn start_picker(&mut self) -> Result<(), String> {
        self.require_idle()?;
        self.retire_for_choice_str()?;
        self.cancel_layer_gesture()?;
        // Contacts already resting on the canvas must not resume navigation
        // after picking. This also invalidates their pending native holds.
        self.touch.cancel_navigation();
        self.interaction.gesture_camera = None;
        self.eyedropper.cancel();
        self.eyedropper.preview_only = true;
        let previous = self.layer_interaction.tool;
        self.eyedropper.picking.previous = Some(if previous.picks_color() {
            LayerCanvasTool::Paint
        } else {
            previous
        });
        self.eyedropper.picking.original = Some(self.state.display_colors().definition());
        self.eyedropper.picking.finishing = false;
        self.eyedropper.picking.touch = None;
        self.eyedropper.picking.held_at = None;
        if self.eyedropper.layer && !self.picker_layer_available() {
            self.eyedropper.layer = false;
        }
        self.layer_interaction.tool = if self.eyedropper.layer {
            LayerCanvasTool::PickLayer
        } else {
            LayerCanvasTool::PickVisible
        };
        self.state.layer_tools.tool = self.layer_interaction.tool;
        self.state.color_picker.preview = None;
        self.refresh_tools();
        self.refresh_commands();
        if let Some(event) = self.cursor.event {
            self.picker_position([event.surface_position.x, event.surface_position.y]);
        }
        Ok(())
    }

    pub(crate) fn cancel_picker(&mut self) -> bool {
        if self.targeted_curve.is_some() {
            if let Err(reason)=self.cancel_targeted_contact() {self.notify(reason);}
            self.targeted_curve=None;
        }
        if self.eyedropper.calibration.take().is_some_and(|calibration| calibration.submitted) {
            self.engine.backend_mut().cancel_snapshot();
        }
        let Some(previous) = self.eyedropper.picking.previous.take() else {
            return false;
        };
        self.eyedropper.cancel();
        self.clear_picker_position();
        self.eyedropper.picking.touch = None;
        self.eyedropper.picking.finishing = false;
        self.interaction.pen_picker_release = None;
        self.state.color_picker.preview = None;
        if self
            .state
            .customization
            .drawer
            .as_ref()
            .is_some_and(|d| d.compact)
        {
            self.state.customization.drawer = None;
        }
        self.layer_interaction.tool = previous;
        self.state.layer_tools.tool = previous;
        self.refresh_tools();
        self.refresh_commands();
        true
    }

    pub(super) fn configure_picker(&mut self, action: ColorPickerAction) -> Result<(), String> {
        match action {
            ColorPickerAction::Settings { anchor } => {
                if self.targeted_curve.is_some() {return Ok(());}
                let control = self.state.anchor_control(anchor).ok_or("Color picker options need a tool anchor")?;
                if self.eyedropper.picking.previous.is_none() { self.start_picker()?; }
                let customized = self.toggle_anchor_drawer(control, anchor)?;
                self.defer_publication(customized);
            }
            ColorPickerAction::Toggle => {
                if !self.cancel_picker() {
                    self.state.color_picker.style = ColorPickerStyle::Glass;
                    self.start_picker()?;
                }
            }
            ColorPickerAction::Style { style } => self.state.color_picker.style = style,
            ColorPickerAction::Editor { original } => {
                original.validate()?;
                self.cancel_picker();
                self.start_picker()?;
                self.eyedropper.editor = true;
                self.eyedropper.picking.original = Some(original);
                self.state.color_picker.picked = None;
            }
            ColorPickerAction::Source { layer } => {
                if self.eyedropper.calibration.is_some() || self.targeted_curve.is_some() { return Ok(()); }
                if layer && !self.picker_layer_available() {
                    return Err(self.localization().text(MessageId::COMMANDS_SAMPLE_NEEDS_PAINT_LAYER).to_string());
                }
                self.eyedropper.layer = layer;
                if self.layer_interaction.tool.picks_color() {
                    self.layer_interaction.tool = if layer {
                        LayerCanvasTool::PickLayer
                    } else {
                        LayerCanvasTool::PickVisible
                    };
                    self.state.layer_tools.tool = self.layer_interaction.tool;
                }
                self.resample_picker();
            }
        }
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn resample_picker(&mut self) {
        self.eyedropper.cancel();
        self.state.color_picker.preview = None;
        if let Some(position) = self.eyedropper.picking.position {
            self.picker_position(position);
        }
    }

    pub(super) fn picking_contact(&self) -> bool {
        let picking = &self.eyedropper.picking;
        picking.previous.is_some()
            && (picking.finishing || picking.touch.is_some() || picking.consumed.iter().any(|(kind, _)| *kind != PointerKind::Touch))
    }

    pub(super) fn finish_picker(&mut self, position: [f32; 2]) {
        if self.eyedropper.calibration.is_some() {
            self.eyedropper.picking.finishing = true;
            self.picker_position(position);
            return;
        }
        // Hover may show the most recently completed sample during motion.
        // Acceptance must use this contact's exact point, never an older readback.
        if self.eyedropper.busy() {
            self.eyedropper.cancel();
        }
        self.picker_position(position);
        self.eyedropper.picking.finishing = true;
    }

    pub(super) fn clear_picker_position(&mut self) {
        self.eyedropper.picking.position = None;
        self.state.color_picker.sample_point = None;
        self.state.color_picker.loupe_point = None;
    }

    pub(super) fn picker_position(&mut self, position: [f32; 2]) {
        if !position.into_iter().all(f32::is_finite) {
            return;
        }
        self.eyedropper.picking.position = Some(position);
        self.state.color_picker.sample_point = Some(position);
        self.state.color_picker.loupe_point = Some(self.loupe_geometry(position).0);
        let point = self.state.camera.input_transform().map(Point {
            x: position[0],
            y: position[1],
        });
        if self.eyedropper.calibration.is_some() {
            self.queue_calibration([point.x, point.y]);
            return;
        }
        let doc = self.engine.document();
        // Even raw-layer sampling is limited to the document, never the surround.
        let inside = point.x >= 0.
            && point.y >= 0.
            && point.x < doc.composition().size[0] as f32
            && point.y < doc.composition().size[1] as f32;
        let (source, extent) = if self.eyedropper.layer && self.picker_layer_available() {
            (
                ColorSampleSource::Source(doc.working.target.expect("available paint target")),
                doc.composition().size,
            )
        } else {
            (ColorSampleSource::Composite, doc.composition().size)
        };
        if inside
            && point.x >= 0.
            && point.y >= 0.
            && point.x < extent[0] as f32
            && point.y < extent[1] as f32
        {
            self.eyedropper
                .queue(source, [point.x.floor() as u32, point.y.floor() as u32]);
        } else {
            self.eyedropper.cancel();
            self.state.color_picker.preview = None;
        }
    }

    pub(super) fn hold_finger_picker(&mut self, id: u64, position: [f32; 2], time_ns: u64) -> Result<UiChange, String> {
        if self.targeted_curve.is_some() || self.eyedropper.picking.previous.is_some() && self.eyedropper.calibration.is_none()
            || self.eyedropper.calibration.is_some() && self.eyedropper.picking.consumed.as_slice() != [(PointerKind::Touch, id)] {
            return Ok(UiChange::default());
        }
        let mut reply = InputReply::default();
        if self.finger.owns(id) { self.withdraw_finger(&mut reply)?; }
        reply.change.cancel_finger = reply.cancel_paint.then_some(id);
        self.cancel_fill_finger(id, position, time_ns);
        if self.interaction.pointer.is_none() && self.require_idle().is_ok() {
            if self.eyedropper.calibration.is_none() {
                if let Some(snapshot) = self.interaction.gesture_camera.take()
                    && let Some(change) = self.restore_gesture_camera(snapshot)
                {
                    reply.change = reply.change.merged(change);
                }
                self.start_picker()?;
                self.eyedropper.picking.consumed.push((PointerKind::Touch, id));
            }
            self.eyedropper.picking.touch = Some(id);
            self.eyedropper.picking.held_at = self.eyedropper.calibration.is_none().then_some(position);
            self.picker_position(position);
            let change = self.changed(regions::COLOR_PREVIEW | regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION, true);
            reply.change = reply.change.merged(change);
        }
        Ok(reply.change)
    }

    pub(super) fn release_held_picker(&mut self, input: &UiInput) -> UiChange {
        let UiInput::Pointer { id, phase: ContactPhase::Down, kind: PointerKind::Touch, .. } = *input else { return UiChange::default() };
        let picking = &self.eyedropper.picking;
        let Some(held) = picking.touch.filter(|&touch| touch != id && picking.held_at.is_some() && !picking.finishing) else { return UiChange::default() };
        let Some(position) = self.touch.contacts.contact_position(held) else { return UiChange::default() };
        let down_ns = self.touch.contacts.first_down_ns();
        self.cancel_picker();
        self.eyedropper.picking.consumed.retain(|&contact| contact != (PointerKind::Touch, held));
        self.touch.clear();
        self.touch.sample(held, ContactPhase::Down, position, down_ns, self.interaction.touch_policy, true);
        self.capture_gesture_camera(true);
        self.add_gesture_camera_member(held, position);
        self.changed(regions::COLOR_PREVIEW | regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION, true)
    }

    pub(super) fn color_picker_input(
        &mut self,
        input: &UiInput,
    ) -> Result<Option<UiChange>, String> {
        if self.targeted_curve.is_some() {return self.targeted_curve_input(input);}
        let mut changed = regions::COLOR_PREVIEW;
        match *input {
            UiInput::Blur => {
                self.eyedropper.picking.consumed.clear();
                // Continue the ordinary blur route to release navigation and keys.
                return Ok(None);
            }
            UiInput::Key {
                ref key,
                pressed: true,
                editing: false,
                ..
            } if key.eq_ignore_ascii_case("escape")
                && self.eyedropper.picking.previous.is_some() =>
            {
                let was_finishing = self.eyedropper.picking.finishing;
                self.cancel_picker();
                if was_finishing {
                    changed |= self.finish_pending_picker_holds()?;
                }
                changed |= regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION;
            }
            UiInput::Pointer {
                id,
                phase,
                kind,
                button,
                position,
                ..
            } => {
                let contact = (kind, id);
                let consumed = self.eyedropper.picking.consumed.contains(&contact);
                if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                    self.eyedropper.picking.consumed.retain(|&p| p != contact);
                }
                let active = self.eyedropper.picking.previous.is_some();
                let picker_held = self.interaction.holds.last().map(|(_, a)| a)
                    == Some(&UiAction::Invoke { command: CommandId::Eyedropper });
                let pass_finishing = !consumed
                    && self.eyedropper.picking.finishing
                    && !picker_held
                    && !self.eyedropper.editor
                    && self.eyedropper.calibration.is_none();
                if !consumed && (!active || pass_finishing || button != PointerButton::Primary || self.navigation_mode().is_some()) {
                    return Ok(None);
                }
                if phase == ContactPhase::Down && !consumed {
                    self.eyedropper.picking.consumed.push(contact);
                }
                if !active || self.eyedropper.picking.finishing {
                    return Ok(Some(UiChange::default()));
                }
                match kind {
                    PointerKind::Touch => {
                        if self.eyedropper.picking.touch == Some(id) {
                            match phase {
                                ContactPhase::Move => {
                                    let policy = contact_gestures::Policy::from(self.interaction.touch_policy);
                                    self.eyedropper.picking.held_at = self.eyedropper.picking.held_at.filter(|&at| !policy.moved_past(at, position));
                                    self.picker_position(position);
                                }
                                ContactPhase::Up => {
                                    self.finish_picker(position);
                                }
                                ContactPhase::Cancel => {
                                    self.cancel_picker();
                                }
                                _ => (),
                            }
                        } else if phase == ContactPhase::Down {
                            if self.eyedropper.picking.touch.is_none() && (self.eyedropper.editor || self.finger_mode() == FingerDrawing::On) {
                                self.eyedropper.picking.touch = Some(id);
                                self.picker_position(position);
                            } else if self.eyedropper.picking.touch.is_some() {
                                if self.picker_layer_available() {
                                    self.configure_picker(ColorPickerAction::Source {
                                        layer: !self.eyedropper.layer,
                                    })?;
                                    changed |= regions::BRUSH;
                                }
                            } else if self.eyedropper.calibration.is_none() {
                                self.cancel_picker();
                                changed |=
                                    regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION;
                            }
                        }
                    }
                    PointerKind::Pen | PointerKind::Mouse => match phase {
                        ContactPhase::Down => {
                            self.interaction.pen_picker_release = None;
                            self.picker_position(position);
                        }
                        ContactPhase::Move if consumed => self.picker_position(position),
                        ContactPhase::Up if consumed => self.finish_picker(position),
                        ContactPhase::Cancel => {
                            self.cancel_picker();
                        }
                        _ => (),
                    },
                }
            }
            _ => return Ok(None),
        }
        if self.eyedropper.picking.previous.is_none() {
            changed |= regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION;
        }
        Ok(Some(self.changed(changed, true)))
    }

    /// Touch lifts the loupe above its contact; sampling and magnification stay
    /// at the contact, including when the loupe is clamped at the edges.
    fn loupe_geometry(&self, position: [f32; 2]) -> ([f32; 2], f32, bool) {
        let picking = &self.eyedropper.picking;
        let scale = self
            .logical_viewport
            .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        let classic = self.state.color_picker.style == ColorPickerStyle::Eyedropper
            && picking.touch.is_none();
        if classic {
            return (position, scale, true);
        }
        let mut center = position;
        if picking.touch.is_some() {
            center[1] -= self.eyedropper.finger_offset.unwrap_or_else(|| crate::finger_loupe_offset(None, scale));
        }
        let radius = crate::LOUPE_RADIUS * scale;
        for (i, value) in center.iter_mut().enumerate() {
            *value = value.clamp(
                radius + 2. * scale,
                (self.state.camera.viewport[i] as f32 - radius - 2. * scale)
                    .max(radius + 2. * scale),
            );
        }
        (center, scale, false)
    }

    /// Physical surface geometry and document-linear colors; display-only GPU
    /// lens samples the existing artwork texture without a CPU image readback.
    pub fn color_loupe(&self) -> Option<crate::ColorLoupe> {
        let picking = &self.eyedropper.picking;
        if self.targeted_curve.is_some() || picking.previous.is_none() || picking.finishing || self.state.settings_open {
            return None;
        }
        let position = picking.position?;
        let (center, scale, classic) = self.loupe_geometry(position);
        let old = picking.original?;
        let new = self.state.color_picker.preview.unwrap_or(old);
        let color = self.engine.document().composition().color;
        let space = color.space;
        let headroom = color.depth.is_float().then(|| self.interface_headroom());
        let ring = |c: layer_core::color::RgbColor| {
            let p = c.linear_in(space).ok()?;
            Some(match headroom {
                Some(h) => {
                    let m = layer_core::color::hdr::map_display_premultiplied([p[0], p[1], p[2], 1.], h);
                    [m[0], m[1], m[2], p[3]]
                }
                None => p,
            })
        };
        let full = ColorPickerOverlay {
            sample_color_only: self.eyedropper.calibration.is_some(),
            center,
            sample: position,
            scale,
            radius: crate::LOUPE_RADIUS,
            classic,
            layer: self.eyedropper.layer && self.picker_layer_available(),
            original: if self.eyedropper.calibration.is_some() { self.state.color_picker.preview.map_or(Some([0.; 4]), |color| color.linear_in(space).ok())? } else { ring(old)? },
            candidate: if self.eyedropper.calibration.is_some() { self.state.color_picker.preview.map_or(Some([0.; 4]), |color| color.linear_in(space).ok())? } else { ring(new)? },
        };
        Some(crate::ColorLoupe { full, finger: picking.touch.is_some() })
    }

    pub fn color_picker_overlay(&self) -> Option<ColorPickerOverlay> {
        self.color_loupe().map(|loupe| loupe.full)
    }
}
