use super::*;
use layer_core::{ColorMixSpace,GradientDefinition,GradientStop};

#[derive(Clone,Debug,PartialEq,Eq,Hash,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum GradientDestination {
    Tool {epoch:u64},
    Effect {layer:u64,key:String,epoch:u64},
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum GradientEdit {
    Stop {index:Option<usize>,position:f32,color:Option<layer_core::color::RgbColor>,remove:bool},
    Position {index:usize,operation:NumericOperation},
    Interpolation {value:ColorMixSpace},
    Reverse,
    UseCurrentColor {index:usize},
    Reset,
    OpenColorMenu {target:Box<GradientColorTarget>},
}
impl GradientDestination {
    pub fn edit_action(&self, edit: GradientEdit, phase: Option<ContactPhase>) -> UiAction {
        let action = EffectAction::Gradient { target: self.clone(), edit };
        UiAction::Effect { action: match phase { Some(phase) => EffectAction::Gesture { phase, action: Box::new(action) }, None => action } }
    }
}
impl GradientEdit {
    pub fn remove_stop(index: usize) -> Self { Self::Stop { index: Some(index), position: 0., color: None, remove: true } }
    pub fn step_stop(index: usize, steps: f64) -> Self { Self::Position { index, operation: NumericOperation::Step { steps } } }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientTrack {
    span: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStopContact {
    pub index: usize,
    existing: Option<usize>,
    position: f32,
    track: GradientTrack,
}

impl GradientTrack {
    pub const INSET: f32 = 6.;
    pub const HIT_RADIUS: f32 = 8.;

    pub fn new(width: f32) -> Self { Self { span: (width - 2. * Self::INSET).max(1.) } }
    pub fn movable_stop(index: usize, count: usize) -> bool { index > 0 && index < count.saturating_sub(1) }
    pub fn x(self, position: f32) -> f32 { Self::INSET + position.clamp(0., 1.) * self.span }
    pub fn begin(self, positions: impl IntoIterator<Item = f32>, x: f32, can_add: bool) -> Option<GradientStopContact> {
        let position = ((x - Self::INSET) / self.span).clamp(0., 1.);
        let mut index = 0;
        for (i, stop) in positions.into_iter().enumerate() {
            if (stop - position).abs() * self.span < Self::HIT_RADIUS {
                return Some(GradientStopContact { index: i, existing: Some(i), position: stop, track: self });
            }
            if stop < position { index = i + 1; }
        }
        can_add.then_some(GradientStopContact { index, existing: None, position, track: self })
    }
}

impl GradientStopContact {
    pub fn existing_stop(self) -> Option<usize> { self.existing }
    pub fn initial_edit(self) -> GradientEdit {
        GradientEdit::Stop { index: self.existing, position: self.position, color: None, remove: false }
    }
    pub fn moved_edit(self, delta_x: f32) -> GradientEdit {
        GradientEdit::Stop { index: Some(self.index), position: (self.position + delta_x / self.track.span).clamp(0., 1.), color: None, remove: false }
    }
}

#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct GradientControls {
    pub destination:GradientDestination,
    pub can_add:bool,
    pub selected:usize,
    pub interpolation_label:String,
    pub interpolations:Vec<(ColorMixSpace,String)>,
    pub reverse_label:String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
}
impl GradientControls {
    pub(super) fn new(destination:GradientDestination,gradient:&GradientDefinition,selected:usize,l:&Localizer)->Self {
        Self {destination,can_add:gradient.stops.len()<32,selected:selected.min(gradient.stops.len().saturating_sub(1)),interpolation_label:l.text(MessageId::RESOURCES_GRADIENT_INTERPOLATION).to_string(),
            interpolations:[(ColorMixSpace::Oklab,MessageId::RESOURCES_GRADIENT_MIX_OKLAB),(ColorMixSpace::LinearRgb,MessageId::RESOURCES_GRADIENT_MIX_LINEAR),(ColorMixSpace::Classic,MessageId::RESOURCES_GRADIENT_MIX_CLASSIC)].map(|(value,id)|(value,l.text(id).to_string())).into(),
            reverse_label:l.text(MessageId::RESOURCES_PARAMETER_GRADIENT_MAP_REVERSE).to_string(),
            trial_serial: None}
    }

    pub fn reverse_item(&self, enabled: bool) -> ToolSetItem {
        ToolSetItem {
            label: self.reverse_label.as_str().into(),
            icon: "flip-horizontal",
            action: self.destination.edit_action(GradientEdit::Reverse, None),
            tap_action: None,
            selected: false,
            enabled,
            disabled_reason: None,
            tooltip: None,
            preview: None,
            changed: false,
        }
    }
}
impl<R:CanvasRenderer> UiSession<R> {
    pub(in crate::session) fn tool_gradient(&self)->GradientDefinition {
        self.layer_interaction.gradient.definition.clone().unwrap_or_else(|| {
            let colors=if self.selection_masks.target().is_some() {&self.selection_masks.colors} else {&self.state.colors};
            GradientDefinition::new(vec![GradientStop {position:0.,color:colors.foreground},GradientStop {position:1.,color:colors.background}])
        })
    }
    pub(in crate::session) fn gradient_tool_options(&self)->Vec<ToolOption> {
        if !matches!(self.layer_interaction.tool,LayerCanvasTool::Gradient {..}) {return Vec::new();}
        let definition=self.tool_gradient();
        let mut control=PropertyControl::new("gradient",&self.localization().text(MessageId::COMMAND_GRADIENT),PropertyKind::Gradient,EffectValue::Gradient(definition.clone()),EffectValue::Gradient(GradientDefinition::default()));
        control.gradient=Some(GradientControls::new(GradientDestination::Tool {epoch:self.state.document_file.epoch},&definition,self.layer_interaction.gradient_stop,self.localization()));
        vec![ToolOption::Choice {id:"gradient-shape",label:self.localization().text(MessageId::RESOURCES_PARAMETER_GRADIENT_FILL_STYLE),
            segmented:true, labeled:false,columns:None,beside:None,before:None,heading:None,reset:None,items:self.group_choices(ToolControlGroup::Slot(ToolSlotId::Gradient),None).into_iter().map(|(_,item)|item).collect()},ToolOption::Gradient(Box::new(control))]
    }
    pub(in crate::session) fn open_gradient_color_menu(&mut self, target: GradientColorTarget) -> Result<u32, String> {
        self.require_idle()?;
        let mut reg = regions::HOST;
        if let Some((color, select)) = self.gradient_color_target(&target, false) {
            if select {
                match &target.destination {
                    GradientDestination::Tool { .. } => {
                        self.layer_interaction.gradient_stop = target.index;
                        self.refresh_document();
                        reg |= regions::DOCUMENT | regions::SETTINGS_BAR;
                    }
                    GradientDestination::Effect { layer, key, .. } => {
                        self.property_editor_mut_for(*layer).select_stop(key, target.index);
                        if self.filter_trial_serial_for(*layer).is_some() {
                            self.refresh_trial_properties();
                        } else {
                            self.refresh_document();
                            reg |= regions::DOCUMENT;
                        }
                        reg |= regions::SETTINGS_BAR;
                    }
                }
            }
            self.request(HostRequestKind::GradientColor { target, color })?;
        }
        Ok(reg)
    }

    pub(super) fn gradient_action(&mut self,target:GradientDestination,edit:GradientEdit)->Result<(),String> {
        let mut gradient=match &target {
            GradientDestination::Tool {epoch}=> {
                if *epoch!=self.state.document_file.epoch || !matches!(self.layer_interaction.tool,LayerCanvasTool::Gradient {..}) {return Ok(());}
                if edit == GradientEdit::Reset {self.layer_interaction.gradient.definition=None;return Ok(());}
                self.tool_gradient()
            },
            GradientDestination::Effect {layer,key,epoch}=> {
                if !self.property_editor_for(*layer).accepts(*layer,*epoch) {return Ok(());}
                if matches!(edit,GradientEdit::Reset) {return self.effect_action_ungated(EffectAction::Reset {layer:*layer,key:key.clone()});}
                let EffectValue::Gradient(gradient)=self.effect_parameter(*layer,key)? else {return Err(self.localization().text(MessageId::RESOURCES_ERROR_GRADIENT_REQUIRED).to_string());};gradient
            },
        };
        let count=gradient.stops.len();
        let selected=match &edit {
            GradientEdit::Reverse=>Some(count-1-self.gradient_stop(&target).min(count-1)),
            GradientEdit::UseCurrentColor {index}|GradientEdit::Position {index,..}|GradientEdit::Stop {index:Some(index),remove:false,..}=>Some(*index),
            GradientEdit::Stop {index:Some(index),remove:true,..}=>Some(if *index>0 && index+1<count {index-1} else {*index}),
            GradientEdit::Stop {index:None,position,..}=>Some(gradient.stops.partition_point(|stop|stop.position<position.clamp(0.,1.))),
            GradientEdit::Interpolation {..}|GradientEdit::Reset|GradientEdit::OpenColorMenu {..}=>None,
        };
        match edit {
            GradientEdit::Reverse=>gradient.reverse(),
            GradientEdit::UseCurrentColor {index}=> {
                let colors=if matches!(target,GradientDestination::Tool {..}) && self.selection_masks.target().is_some() {&self.selection_masks.colors} else {&self.state.colors};
                let stop=gradient.stops.get_mut(index).ok_or_else(||self.localization().text(MessageId::RESOURCES_ERROR_UNKNOWN_GRADIENT_STOP).to_string())?;
                stop.color=colors.definition();
            },
            GradientEdit::Interpolation {value}=>gradient.interpolation=value,
            GradientEdit::Position {index,operation}=> {
                let stop=gradient.stops.get(index).ok_or_else(||self.localization().text(MessageId::RESOURCES_ERROR_UNKNOWN_GRADIENT_STOP).to_string())?;
                if matches!(operation,NumericOperation::Step {steps} if steps==0.) {return Ok(());}
                let position=NumericControl::percent().resolve(f64::from(stop.position),operation).map_err(|reason|reason.message(self.localization()))?.value as f32;
                move_stop(&mut gradient,index,position);
            },
            GradientEdit::Stop {index,position,color,remove}=> {
                if !position.is_finite() {return Err(self.localization().text(MessageId::RESOURCES_ERROR_INVALID_GRADIENT_POSITION).to_string());}
                if let Some(index)=index {
                    if index>=gradient.stops.len() {return Err(self.localization().text(MessageId::RESOURCES_ERROR_UNKNOWN_GRADIENT_STOP).to_string());}
                    if remove {
                        if GradientTrack::movable_stop(index, gradient.stops.len()) {gradient.stops.remove(index);}
                    } else {
                        move_stop(&mut gradient,index,position);
                        if let Some(color)=color {gradient.stops[index].color=color;}
                    }
                } else if !remove && gradient.stops.len()<32 {
                    let position=position.clamp(0.,1.);
                    if !gradient.stops.iter().any(|stop|stop.position==position) {
                        let color=match color {Some(color)=>color,None=>gradient.sample(position,self.engine.document().composition().color.space)?};
                        let index=gradient.stops.partition_point(|stop|stop.position<position);
                        gradient.stops.insert(index,GradientStop {position,color});
                    }
                }
            },
            _=>return Ok(()),
        }
        gradient.validate()?;
        if let Some(index)=selected {
            match &target {
                GradientDestination::Tool {..}=>self.layer_interaction.gradient_stop=index,
                GradientDestination::Effect {layer,key,..}=>self.property_editor_mut_for(*layer).select_stop(key,index),
            }
        }
        match target {
            GradientDestination::Tool {..}=>self.layer_interaction.gradient.definition=Some(gradient),
            GradientDestination::Effect {layer,key,..}=>self.effect_action_ungated(EffectAction::Set {layer,key,value:EffectValue::Gradient(gradient)})?,
        }
        Ok(())
    }
    fn gradient_stop(&self,target:&GradientDestination)->usize {
        match target {
            GradientDestination::Tool {..}=>self.layer_interaction.gradient_stop,
            GradientDestination::Effect {layer,key,..}=>self.property_editor_for(*layer).stop(key),
        }
    }
}
fn move_stop(gradient:&mut GradientDefinition,index:usize,position:f32) {
    if GradientTrack::movable_stop(index, gradient.stops.len()) {
        let lower=gradient.stops[index-1].position.next_up();let upper=gradient.stops[index+1].position.next_down();
        if lower<=upper {gradient.stops[index].position=position.clamp(lower,upper);}
    }
}

#[cfg(test)]
mod track_tests {
    use super::*;

    #[test]
    fn gradient_contact_preserves_native_overlap_and_endpoint_rules() {
        let track = GradientTrack::new(112.);
        let stops = [0., 0.49, 0.51, 1.];
        let overlap = track.begin(stops, track.x(0.51), true).unwrap();
        assert_eq!(overlap.index, 1, "first native stop in overlapping hit radius");
        assert_eq!(overlap.initial_edit(), GradientEdit::Stop { index: Some(1), position: 0.49, color: None, remove: false });
        let insert = track.begin(stops, track.x(0.25), true).unwrap();
        assert_eq!(insert.index, 1);
        assert_eq!(insert.initial_edit(), GradientEdit::Stop { index: None, position: 0.25, color: None, remove: false });
        assert_eq!(insert.moved_edit(25.), GradientEdit::Stop { index: Some(1), position: 0.5, color: None, remove: false });
        assert!(track.begin(stops, track.x(0.25), false).is_none());
        for (index, position, delta) in [(0, 0., -100.), (3, 1., 100.)] {
            let endpoint = track.begin(stops, track.x(position), false).unwrap();
            assert_eq!(endpoint.index, index);
            assert_eq!(endpoint.moved_edit(delta), GradientEdit::Stop { index: Some(index), position, color: None, remove: false });
        }
    }
}
