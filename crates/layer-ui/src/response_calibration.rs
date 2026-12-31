use crate::{Bounds, ContactPhase, CurveEditorAction, CurveDomain, CurveAxisView, CurveControls,
    CurveEditorView, Localizer, MessageId, PressureCalibrationView, UiSession};
use layer_core::{PressureResponse, TiltResponse};
use layer_engine::{PressureCurve, TiltCurve};

pub(crate) trait EditableResponse: Clone + PartialEq + Default {
    type Compiled: Clone + Default;
    fn points(&self) -> Vec<[f32;2]>;
    fn set_point(&mut self, index:usize, point:[f32;2]) -> bool;
    fn insert(&mut self, point:[f32;2]) -> Option<usize>;
    fn remove(&mut self, index:usize) -> bool;
    fn compile(&self) -> Self::Compiled;
    fn map(compiled:&Self::Compiled,input:f32)->f32;
    fn sensitivity_enabled(&self,more:bool)->bool;
    fn sensitivity(&mut self,more:bool)->usize;
}
impl EditableResponse for PressureResponse {
    type Compiled=PressureCurve;
    fn points(&self)->Vec<[f32;2]> { self.points().to_vec() }
    fn set_point(&mut self,index:usize,point:[f32;2])->bool { self.set_point(index,point) }
    fn insert(&mut self,point:[f32;2])->Option<usize> { self.insert(point) }
    fn remove(&mut self,index:usize)->bool { self.remove(index) }
    fn compile(&self)->PressureCurve { self.clone().into() }
    fn map(compiled:&PressureCurve,input:f32)->f32 { compiled.map(input) }
    fn sensitivity_enabled(&self,more:bool)->bool { if more { self.points()[0][1]<self.points()[1][1] } else { self.points()[0][1]>0. } }
    fn sensitivity(&mut self,more:bool)->usize {
        let mut first=self.points()[0];first[1]+=if more {0.025}else{-0.025};self.set_point(0,first);0
    }
}
impl EditableResponse for TiltResponse {
    type Compiled=TiltCurve;
    fn points(&self)->Vec<[f32;2]> { self.points() }
    fn set_point(&mut self,index:usize,point:[f32;2])->bool { self.set_point(index,point) }
    fn insert(&mut self,point:[f32;2])->Option<usize> { self.insert(point) }
    fn remove(&mut self,index:usize)->bool { self.remove(index) }
    fn compile(&self)->TiltCurve { TiltCurve::new(&layer_core::TiltCalibration{response:self.clone(),axes:Default::default()},Default::default()) }
    fn map(compiled:&TiltCurve,input:f32)->f32 { compiled.response(input) }
    fn sensitivity_enabled(&self,more:bool)->bool { self.sensitivity_enabled(more) }
    fn sensitivity(&mut self,more:bool)->usize { self.sensitivity(more);self.points().len()-1 }
}

pub(super) struct PointDrag<R> { baseline: R, index: Option<usize>, press: [f32; 2], extent: [f32; 2], pub(super) contact: Option<crate::ContactId> }

#[derive(Clone, Copy, Default)]
pub(crate) struct ResponseArea { pub bounds: Bounds, pub caption_buttons: [Bounds; 2] }

const FLOATING_DRAG_THRESHOLD: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FloatingFrame {
    pub bounds: Option<Bounds>,
    drag: Option<(Bounds, [f32; 2], bool)>,
}

impl FloatingFrame {
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn clamp(mut bounds: Bounds, area: ResponseArea) -> Bounds {
        let ResponseArea { bounds: area, caption_buttons } = area;
        if [bounds.width, bounds.height, area.width, area.height].iter().any(|v| !v.is_finite() || *v <= 0.) {
            return bounds;
        }
        bounds.width = bounds.width.min(area.width);
        bounds.height = bounds.height.min(area.height);
        let inside = |b: Bounds| Bounds { x: b.x.clamp(area.x, area.x + (area.width - b.width)), y: b.y.clamp(area.y, area.y + (area.height - b.height)), ..b };
        let clear = |b: Bounds| caption_buttons.iter().all(|c| b.intersection(*c).is_none());
        let placed = inside(bounds);
        let distance = |m: &Bounds| (m.x - placed.x).abs() + (m.y - placed.y).abs();
        if clear(placed) {
            placed
        } else {
            caption_buttons.iter().filter(|c| c.width > 0. && c.height > 0.)
                .flat_map(|c| [Bounds { y: c.y + c.height, ..placed }, Bounds { x: c.x - placed.width, ..placed }, Bounds { x: c.x + c.width, ..placed }])
                .filter(|m| inside(*m) == *m && clear(*m))
                .min_by(|m, n| distance(m).total_cmp(&distance(n)))
                .unwrap_or(placed)
        }
    }
    pub fn fit(&mut self, extent: [f32; 2], area: ResponseArea) {
        if extent.iter().chain(&[area.bounds.width, area.bounds.height]).any(|v| !v.is_finite() || *v <= 0.) { return; }
        let b = self.bounds.unwrap_or_default();
        self.place(Self::clamp(Bounds { x: b.x + b.width - extent[0], width: extent[0], height: extent[1], ..b }, area));
    }
    pub fn place(&mut self, bounds: Bounds) {
        self.bounds = Some(bounds);
        if let Some((origin, _, _)) = &mut self.drag {
            (origin.width, origin.height) = (bounds.width, bounds.height);
        }
    }
    pub fn drag(&mut self, phase: ContactPhase, position: [f32; 2], area: ResponseArea) -> Option<Bounds> {
        if position.iter().chain(&[area.bounds.x, area.bounds.y, area.bounds.width, area.bounds.height]).any(|v| !v.is_finite()) {
            return None;
        }
        match phase {
            ContactPhase::Down => { self.drag = self.bounds.map(|b| (b, position, false)); None }
            ContactPhase::Move | ContactPhase::Up => {
                let (origin, press, mut moved) = self.drag?;
                let (dx, dy) = (position[0] - press[0], position[1] - press[1]);
                if !moved && dx.hypot(dy) >= FLOATING_DRAG_THRESHOLD {
                    moved = true;
                }
                if !moved {
                    if phase == ContactPhase::Up { self.drag = None; }
                    return None;
                }
                let b = Bounds { x: origin.x + dx, y: origin.y + dy, ..origin };
                let clamped = Self::clamp(b, area);
                self.bounds = Some(clamped);
                if phase == ContactPhase::Up {
                    self.drag = None;
                    Some(clamped)
                } else {
                    self.drag = Some((origin, press, true));
                    None
                }
            }
            ContactPhase::Cancel => { self.cancel(); self.bounds = self.bounds.map(|b| Self::clamp(b, area)); None }
        }
    }
    pub fn cancel(&mut self) {
        if let Some((b, _, _)) = self.drag.take() { self.bounds = Some(b); }
    }
}

pub(crate) struct Calibration<R: EditableResponse> {
    pub(crate) id: u32,
    pub(super) draft: Option<R>,
    pub(super) compiled: R::Compiled,
    pub(super) selected: Option<usize>,
    pub(super) epoch: u64,
    pub(super) point_drag: Option<PointDrag<R>>,
    pub(super) frame: FloatingFrame,
}

impl<R: EditableResponse> Default for Calibration<R> {
    fn default() -> Self { Self { id: 0, draft:None, compiled:Default::default(), selected:None, epoch:0, point_drag:None, frame:FloatingFrame::default() } }
}

impl<R: EditableResponse> Calibration<R> {
    pub fn sensitivity(&mut self,more:bool) {
        if let Some(draft)=&mut self.draft { self.selected=Some(draft.sensitivity(more));self.compile(); }
    }
    pub fn drag(&mut self,phase:ContactPhase,position:[f32;2],area:ResponseArea) {
        self.frame.drag(phase, position, area);
    }
    pub fn view_as(&self,l:&Localizer,scale:crate::DrawerScale,title:MessageId,less:MessageId,more:MessageId,domain:CurveDomain)->Option<PressureCalibrationView> {
        let draft=self.source()?;let points=draft.points();
        let axis=|id|CurveAxisView {label:l.text(id).to_string(),minimum:domain.axis_text(0.),maximum:domain.axis_text(1.),white:None};
        Some(PressureCalibrationView {id: self.id, dialog:crate::DialogIntent::canvas_panel(false),bounds:self.frame.bounds.unwrap_or(Bounds{x:500.,y:64.,width:384.,height:360.}),placed:self.frame.bounds.is_some(),tile_scale:scale.factor(),
            axis_gutter:CurveDomain::Percent.axis_text(1.),
            graph_minimum:[CurveEditorView::MINIMUM[0].max(CurveEditorView::MINIMUM[1]);2],
            title:l.text(title).to_string(),close:l.text(MessageId::COMMON_CLOSE).to_string(),firmer:l.text(less).to_string(),lighter:l.text(more).to_string(),
            reset:l.text(MessageId::COMMON_RESET).to_string(),cancel:l.text(MessageId::COMMON_CANCEL).to_string(),apply:l.text(MessageId::COMMON_APPLY).to_string(),
            firmer_enabled:draft.sensitivity_enabled(false),lighter_enabled:draft.sensitivity_enabled(true),
            editor:CurveEditorView {controls:CurveControls {control_polygon:true,coordinate_readouts:false,inset:8.,epoch:self.epoch,numeric:domain.numeric(),selected:self.selected,
                input:None,output:None,axes:[axis(MessageId::RESOURCES_SECTION_LEVELS_INPUT),axis(MessageId::RESOURCES_SECTION_LEVELS_OUTPUT)],domain,
                help:l.text(MessageId::PRESSURE_CURVE_HELP).to_string(),reset_label:l.text(MessageId::COMMON_RESET).to_string()},
                points,plot:(0..=256).map(|i|{let x=i as f32/256.;[x,R::map(&self.compiled,x)]}).collect(),marker:None,modified:draft!=&R::default()}})
    }
    pub fn input_busy(&self) -> bool { self.point_drag.is_some() || self.frame.dragging() }
    pub fn source(&self) -> Option<&R> { self.draft.as_ref() }
    pub fn curve(&self) -> R::Compiled { self.compiled.clone() }
    pub fn open(&mut self, id: u32, current: &R) {
        if self.draft.is_some() { return; }
        self.id = id;
        self.epoch = u64::from(id);
        self.frame.bounds = None;
        self.replace_response(current);
    }
    pub fn replace_response(&mut self,current:&R) {
        self.draft = Some(current.clone()); self.compiled = current.compile(); self.selected = Some(0);
        self.point_drag=None;
    }
    pub fn close(&mut self) -> Option<R> {
        self.point_drag = None;
        self.frame.cancel();
        self.draft.take()
    }
    pub fn fit(&mut self, extent: [f32; 2], area: ResponseArea) -> Option<CurveEditorAction> {
        let before = self.frame.bounds;
        self.frame.fit(extent, area);
        (self.frame.bounds != before && self.point_drag.is_some())
            .then_some(CurveEditorAction::Contact { epoch: self.epoch, phase: ContactPhase::Cancel, point: [0.; 2], extent: [1.; 2], pick_radius: None, contact: self.point_drag.as_ref().and_then(|drag| drag.contact) })
    }
    fn finish_contact(&mut self, contact: Option<crate::ContactId>, cancel: bool) -> bool {
        let Some(drag) = self.point_drag.take_if(|drag| drag.contact == contact) else { return false };
        if cancel && let Some(draft) = &mut self.draft {
            *draft = drag.baseline;
            self.selected = None;
        }
        true
    }
    pub(super) fn end_held(&mut self, cancel: bool) -> bool {
        let contact = self.point_drag.as_ref().and_then(|d| d.contact);
        self.finish_contact(contact, cancel)
    }
    pub(super) fn apply_curve_action(&mut self, action: CurveEditorAction) -> (bool, Option<crate::ContactId>) {
        let down = match &action {
            CurveEditorAction::Contact { phase: ContactPhase::Down, contact, .. } => *contact,
            _ => None,
        };
        let cancelled = self.action(action);
        let admitted = down.filter(|id| self.point_drag.as_ref().is_some_and(|d| d.contact == Some(*id)));
        (cancelled, admitted)
    }
    pub fn action(&mut self, action: CurveEditorAction) -> bool {
        let Some(draft) = &mut self.draft else { return false; };
        let mut cancelled=false;
        match action {
            CurveEditorAction::Contact { epoch, phase, point, extent, pick_radius, contact } => {
                if epoch != self.epoch || point.iter().any(|v| !v.is_finite()) { return false; }
                match phase {
                    ContactPhase::Down => {
                        if self.point_drag.is_some() || extent.iter().any(|v| !v.is_finite() || *v <= 0.) { return false; }
                        let baseline = draft.clone();
                        let radius = pick_radius.unwrap_or(super::effects::curves::CURVE_PICK_RADIUS_PRECISE);
                        let index = super::effects::curves::hit_within(&draft.points(), point, extent, radius)
                            .or_else(|| draft.insert([point[0] / extent[0], 1. - point[1] / extent[1]]));
                        self.selected = index;
                        if let Some(index) = index { self.point_drag = Some(PointDrag { baseline, index: Some(index), press: point, extent, contact }); }
                    }
                    ContactPhase::Move | ContactPhase::Up => {
                        if self.point_drag.as_ref().is_none_or(|drag| drag.contact != contact) {
                            return false;
                        }
                        if let Some(drag) = &mut self.point_drag && let Some(index) = drag.index {
                            let origin = drag.baseline.points().get(index).copied()
                                .filter(|_| drag.baseline.points().len() == draft.points().len())
                                .unwrap_or([drag.press[0] / drag.extent[0], 1. - drag.press[1] / drag.extent[1]]);
                            draft.set_point(index, [origin[0] + (point[0] - drag.press[0]) / drag.extent[0],
                                origin[1] - (point[1] - drag.press[1]) / drag.extent[1]]);
                            if crate::curve_editor::dragged_outside(point, drag.extent) && draft.remove(index) {
                                self.selected = None; drag.index = None;
                            }
                        }
                        if phase == ContactPhase::Up { self.finish_contact(contact, false); }
                    }
                    ContactPhase::Cancel => { cancelled = self.finish_contact(contact, true); }
                }
            }
            CurveEditorAction::RemoveAt { epoch, point, extent, point_count, first_point, pick_radius, contact } => {
                if epoch != self.epoch { return false; }
                if contact.is_some() {
                    let Some(drag) = self.point_drag.take_if(|drag| drag.contact == contact) else {
                        return false;
                    };
                    *draft = drag.baseline;
                    cancelled = true;
                } else if self.point_drag.as_ref().is_some_and(|drag| drag.contact.is_some()) {
                    return false;
                } else if let Some(drag) = self.point_drag.take() {
                    *draft = drag.baseline;
                    cancelled = true;
                }
                let radius = pick_radius.unwrap_or(super::effects::curves::CURVE_PICK_RADIUS_PRECISE);
                if point_count.is_some_and(|count| count != draft.points().len()) {
                    self.selected = None;
                } else if let Some(index) = super::effects::curves::removable_hit(&draft.points(), first_point, point, extent, radius) && draft.remove(index) {
                    self.selected = None;
                    cancelled = false;
                }
            }
            CurveEditorAction::Key { epoch, key_event, pressed, modifiers, .. } => {
                if epoch != self.epoch || !pressed { return false; }
                if key_event == "Escape" {
                    if let Some(drag) = self.point_drag.take() { *draft = drag.baseline; self.selected = None; cancelled=true; }
                    else if self.frame.dragging() { self.frame.cancel(); }
                } else if let Some(index) = self.selected.filter(|i| *i < draft.points().len()) {
                    if key_event == "Delete" || key_event == "Backspace" { if draft.remove(index) { self.selected = None; } }
                    else {
                        let step = if modifiers.shift { 0.05 } else { 0.005 };
                        let mut point = draft.points()[index];
                        match key_event.as_str() { "ArrowLeft" => point[0] -= step, "ArrowRight" => point[0] += step,
                            "ArrowUp" => point[1] += step, "ArrowDown" => point[1] -= step, _ => return false }
                        draft.set_point(index, point);
                    }
                }
            }
            CurveEditorAction::Reset => { *draft = R::default(); self.selected = Some(0); self.point_drag = None; },
            CurveEditorAction::Number { .. } | CurveEditorAction::Gesture { .. } => {},
        }
        cancelled
    }
    pub fn compile(&mut self) { if let Some(draft) = &self.draft { self.compiled = draft.compile(); } }
}

impl<R: layer_render::CanvasRenderer> UiSession<R> {
    pub(crate) fn floating_panel_scale(&self) -> crate::DrawerScale {
        self.logical_viewport.map_or_else(crate::DrawerScale::dialog, crate::DrawerScale::floating_panel)
    }
    pub(crate) fn response_calibration_area(&self, viewport: [f32; 2]) -> ResponseArea {
        let [left, right, height] = self.state.workspace.layout.titlebar_insets;
        ResponseArea { bounds: self.phone_layout().map_or(Bounds { x: 0., y: 0., width: viewport[0], height: viewport[1] }, |phone| phone.clear_area),
            caption_buttons: [Bounds { x: 0., y: 0., width: left, height }, Bounds { x: viewport[0] - right, y: 0., width: right, height }] }
    }
    pub(crate) fn response_calibration_placement(&self,extent:[f32;2],viewport:[f32;2])->Option<Bounds> {
        if extent.iter().chain(&viewport).any(|v|!v.is_finite() || *v<=0.) {return None;}
        if let Some(phone) = self.phone_layout() { return crate::DialogPresentation::CanvasPanel(phone.clear_area).bounds(|| extent); }
        let layout=self.layout(viewport);let mut area=layout.work_area;
        if layout.status.height>0. {area.height=area.height.min((layout.status.y-area.y).max(0.));}
        let mut obstacles:Vec<_>=layout.groups.iter().map(|g|g.bounds)
            .chain(layout.collapsed.iter().filter_map(|c|c.open.as_ref().map(|o|o.bounds))).collect();
        let customization=&self.state.customization;
        for drawer in customization.column_drawers.iter().chain(customization.drawer.iter()) {
            let measured=if let crate::DrawerAnchor::Column{group,..}=drawer.anchor {
                customization.column_drawer_bounds.iter().find(|m|m.group==group).map(|m|m.bounds)
            } else {None};
            if let Some(bounds)=measured.or_else(||customization.drawer_placement(drawer,&self.layout_resolve_input(),viewport,&vec![viewport[1];drawer.columns.len()]).map(|p|p.bounds)) {
                obstacles.push(bounds);
            }
        }
        Some(place_response_calibration(area,&obstacles,extent,viewport))
    }
}

fn place_response_calibration(area:Bounds,obstacles:&[Bounds],extent:[f32;2],viewport:[f32;2])->Bounds {
    let margin=16.;let [width,height]=[extent[0].min(viewport[0]),extent[1].min(viewport[1])];
    let range=|start:f32,length:f32,size:f32,limit:f32| {
        let low=(start+margin).clamp(0.,limit-size);let high=(start+length-size-margin).clamp(0.,limit-size);
        if low<=high {(low,high)} else {let center=(start+(length-size)*0.5).clamp(0.,limit-size);(center,center)}
    };
    let (left,right)=range(area.x,area.width,width,viewport[0]);let (top,bottom)=range(area.y,area.height,height,viewport[1]);
    let padded:Vec<_>=obstacles.iter().map(|b|Bounds{x:b.x-margin,y:b.y-margin,width:b.width+2.*margin,height:b.height+2.*margin}).collect();
    let mut xs=vec![right,left];let mut ys=vec![top,bottom];
    for b in &padded {xs.extend([(b.x-width).clamp(left,right),(b.x+b.width).clamp(left,right)]);ys.extend([(b.y-height).clamp(top,bottom),(b.y+b.height).clamp(top,bottom)]);}
    let score=|b:Bounds| {
        let overlap:f32=padded.iter().filter_map(|o|b.intersection(*o)).map(|b|b.width*b.height).sum();
        (overlap,(b.x-right).powi(2)+(b.y-top).powi(2))
    };
    xs.into_iter().flat_map(|x|ys.iter().map(move |&y|Bounds{x,y,width,height}))
        .min_by(|a,b|{let (oa,da)=score(*a);let (ob,db)=score(*b);oa.total_cmp(&ob).then_with(||da.total_cmp(&db))}).unwrap()
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    #[test]
    fn measured_response_panels_fill_fractional_work_areas_without_inverting_clamp_bounds() {
        fn fills<R:EditableResponse>(bounds:Bounds) {
            let mut calibration=Calibration::<R>::default();let area=ResponseArea{bounds,..Default::default()};
            calibration.fit([384.,360.],area);
            assert_eq!(calibration.frame.bounds,Some(bounds));
            calibration.drag(ContactPhase::Down,[0.,0.],area);
            calibration.drag(ContactPhase::Up,[100.,100.],area);
            assert_eq!(calibration.frame.bounds,Some(bounds));
        }
        for area in [Bounds{x:0.,y:47.333336,width:320.,height:225.33333},Bounds{x:47.333336,y:0.,width:225.33333,height:320.}] {
            fills::<PressureResponse>(area);
            fills::<TiltResponse>(area);
        }
    }
    #[test]
    fn a_measure_during_a_panel_drag_keeps_the_pointer_anchor_and_the_new_extent_inside_the_new_area() {
        let area=|width,height| ResponseArea{bounds:Bounds{x:0.,y:0.,width,height},..Default::default()};
        let wide=area(1440.,900.);
        for release in [ContactPhase::Up,ContactPhase::Cancel] {
            for resized in [wide,area(1200.,700.)] {
                let mut frame=FloatingFrame::default();
                frame.fit([384.,360.],wide);
                frame.bounds=frame.bounds.map(|b| Bounds{x:1000.,..b});
                frame.drag(ContactPhase::Down,[1020.,20.],wide);
                frame.fit([414.,420.],resized);
                frame.drag(ContactPhase::Move,[920.,60.],resized);
                frame.drag(release,[920.,60.],resized);
                let bounds=frame.bounds.unwrap();
                let x=if release==ContactPhase::Up {900f32} else {1000.};
                assert_eq!([bounds.x,bounds.y,bounds.width,bounds.height],[x.min(resized.bounds.width-414.),if release==ContactPhase::Up {40.} else {0.},414.,420.],"{release:?} {:?}",resized.bounds);
            }
        }
    }
    #[test]
    fn response_placement_avoids_floating_panels_and_drawers_with_a_common_margin() {
        let area=Bounds{x:300.,y:100.,width:1000.,height:800.};let viewport=[1600.,1000.];let extent=[384.,600.];
        let panel=Bounds{x:1000.,y:100.,width:280.,height:700.};
        let placed=place_response_calibration(area,&[panel],extent,viewport);
        assert_eq!(placed.x+placed.width,panel.x-16.);assert_eq!(placed.y,area.y+16.);
        let drawer=Bounds{x:800.,y:100.,width:300.,height:80.};
        let placed=place_response_calibration(area,&[drawer],extent,viewport);
        assert_eq!(placed.y,drawer.y+drawer.height+16.);assert_eq!(placed.x+placed.width,area.x+area.width-16.);
    }
    #[test]
    fn response_placement_keeps_controls_inside_a_window_when_the_canvas_is_too_small() {
        for viewport in [[320.,360.],[640.,480.],[1600.,1000.]] {
            let area=Bounds{x:viewport[0]-100.,y:60.,width:80.,height:viewport[1]-100.};
            let placed=place_response_calibration(area,&[],[384.,622.],viewport);
            assert!(placed.x>=0. && placed.y>=0. && placed.x+placed.width<=viewport[0] && placed.y+placed.height<=viewport[1]);
        }
    }
}
