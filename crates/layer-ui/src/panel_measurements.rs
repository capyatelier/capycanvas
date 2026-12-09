use crate::{Panel,PanelMeasurement,PanelScrollMeasurement};
use serde::{Deserialize,Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightRequest {
    pub minimum: f32,
    pub natural: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelHeightForWidth {
    ColorWheel { hdr: bool },
}

impl PanelHeightForWidth {
    fn measure(self, width: f32) -> HeightRequest {
        let inset = 2. * crate::PANEL_CONTENT_INSET;
        let size = match self {
            Self::ColorWheel { hdr } => crate::ColorPanelLayout::height_for_width(width - inset, hdr),
        };
        HeightRequest { minimum: size.minimum + inset, natural: size.natural + inset }
    }
}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct PanelMeasurementIdentity {
    pub panel:Panel,
    pub tab:String,
    pub body:String,
    pub cacheable:bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_for_width: Option<PanelHeightForWidth>,
}

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
pub struct PanelMeasurementRequest {
    #[serde(flatten)]
    pub identity:PanelMeasurementIdentity,
    pub width:f32,
    pub tab_measured:bool,
    pub body_measured:bool,
}

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
pub struct PanelMetricContext {
    pub generation:u64,
    pub scale:f32,
    #[serde(default)]
    pub layout_grid:f32,
    pub text_scale:f32,
    pub style:String,
}
impl PanelMetricContext {
    fn same_metrics(&self,other:&Self)->bool {
        self.generation==other.generation&&self.scale==other.scale&&self.layout_grid==other.layout_grid&&self.text_scale==other.text_scale&&self.style==other.style
    }
    fn validate(&self)->Result<(),String> {
        if self.generation==0||self.generation>9_007_199_254_740_991
            ||![self.scale,self.text_scale].into_iter().all(|v|v.is_finite()&&(0.1..=16.).contains(&v))
            ||!self.layout_grid.is_finite()||self.layout_grid!=0.&&!((1./1024.)..=16.).contains(&self.layout_grid)
            ||self.style.is_empty()||self.style.len()>256 {return Err("Invalid panel metric context".into());}
        Ok(())
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
pub struct PanelBodyMeasurement {
    pub actual_width:f32,
    pub content_height:f32,
    pub scroll:Option<PanelScrollMeasurement>,
}

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
pub struct PanelMeasurementReport {
    pub request:PanelMeasurementRequest,
    pub context:PanelMetricContext,
    pub tab_widths:Option<[f32;2]>,
    pub body:Option<PanelBodyMeasurement>,
}

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelMeasurementBatch {
    pub context:PanelMetricContext,
    pub reports:Vec<PanelMeasurementReport>,
}

impl PanelMeasurementBatch {
    pub fn measure(
        context: PanelMetricContext, requests: Vec<PanelMeasurementRequest>,
        mut body: impl FnMut(Panel, f32) -> Option<PanelBodyMeasurement>,
        mut tabs: impl FnMut(Panel) -> Option<[f32; 2]>,
    ) -> Self {
        let reports = requests.into_iter().filter_map(|request| {
            let panel = request.identity.panel;
            let tab_widths = tabs(panel);
            let body = match request.identity.height_for_width {
                Some(_) => None,
                None => Some(body(panel, request.width)?),
            };
            (tab_widths.is_some() || body.is_some()).then(|| PanelMeasurementReport {
                request, context: context.clone(), tab_widths, body,
            })
        }).collect();
        Self { context, reports }
    }
}

#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
pub(crate) struct PanelMeasurementCache {
    pub identities:Vec<PanelMeasurementIdentity>,
    pub context:Option<PanelMetricContext>,
    tabs:Vec<MeasuredTab>,
    bodies:Vec<MeasuredBody>,
}

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
struct MeasuredTab {panel:Panel,key:String,context:PanelMetricContext,widths:[f32;2]}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
struct MeasuredBody {panel:Panel,key:String,context:PanelMetricContext,width:f32,body:PanelBodyMeasurement,verified:bool}

pub(crate) fn panel_measurement_width(width:f32)->f32 {(width*64.).round()/64.}

impl PanelMeasurementCache {
    pub fn for_publication(mut self)->Self {for body in &mut self.bodies {body.verified=false;}self}
    pub fn freeze_non_analytical(&self, requests: &[PanelMeasurementRequest]) -> Self {
        let mut frozen = self.clone();
        frozen.bodies = requests.iter()
            .filter(|request| request.identity.height_for_width.is_none())
            .filter_map(|request| self.body_entry(request, Some(request.width)).or_else(|| self.body_entry(request, None)).cloned())
            .collect();
        frozen
    }
    pub fn accept_missing(&self, live: &Self) -> Self {
        let mut next = self.clone();
        if next.context.is_none() {
            next.context = live.context.clone();
        }
        next.identities = live.identities.clone();
        for tab in &live.tabs {
            if !next.tabs.iter().any(|existing| existing.panel == tab.panel && existing.key == tab.key) {
                next.tabs.push(tab.clone());
            }
        }
        for body in &live.bodies {
            let analytical = live.identities.iter().find(|id| id.panel == body.panel)
                .is_some_and(|id| id.height_for_width.is_some());
            if !analytical && !next.bodies.iter().any(|existing| existing.panel == body.panel && existing.key == body.key) {
                next.bodies.push(body.clone());
            }
        }
        next
    }
    pub fn with_context(&self,context:PanelMetricContext)->Result<Self,String> {
        context.validate()?;
        if let Some(current)=&self.context {
            if context.generation<current.generation {return Ok(self.clone());}
            if context.generation==current.generation&&!context.same_metrics(current) {
                return Err("Panel metrics changed without advancing their generation".into());
            }
        }
        let mut cache=self.clone();
        if cache.context.as_ref()!=Some(&context) {cache.tabs.clear();cache.bodies.clear();}
        cache.context=Some(context);Ok(cache)
    }
    pub fn accept(&self,batch:PanelMeasurementBatch)->Result<Self,String> {
        self.with_context(batch.context)?.with_reports(batch.reports)
    }
    pub fn with_reports(&self,reports:Vec<PanelMeasurementReport>)->Result<Self,String> {
        if reports.len()>256 {return Err("Too many panel measurements".into());}
        if reports.iter().enumerate().any(|(index,report)|reports[..index].iter().any(|previous|previous.request.identity.panel==report.request.identity.panel)) {
            return Err("Duplicate panel measurement".into());
        }
        let mut cache=self.clone();
        for mut report in reports {
            if report.request.identity.tab.len()>64||report.request.identity.body.len()>64 {return Err("Invalid panel measurement identity".into());}
            report.context.validate()?;
            let finite=|v:f32|v.is_finite()&&(0.0..1_000_000.0).contains(&v);
            if !finite(report.request.width)||report.request.width<=0.
                ||report.tab_widths.is_some_and(|widths|widths.into_iter().any(|v|!finite(v)||v<=0.))
                ||report.body.is_some_and(|b|!finite(b.actual_width)||!finite(b.content_height)
                    ||b.scroll.is_some_and(|s|!finite(s.fixed_height)||!finite(s.unit_height)||s.fixed_height>b.content_height)) {
                return Err("Invalid panel measurement".into());
            }
            if cache.context.as_ref().is_some_and(|c|!report.context.same_metrics(c)){continue;}
            let Some(identity)=cache.identities.iter().find(|i|i.panel==report.request.identity.panel) else {continue;};
            if report.request.identity.tab!=identity.tab {report.tab_widths=None;}
            if report.request.identity.body!=identity.body||report.body.is_some_and(|body|body.actual_width==0.
                ||(body.actual_width-report.request.width).abs()*report.context.scale>1.) {report.body=None;}
            if report.tab_widths.is_none()&&report.body.is_none(){continue;}
            cache.context=Some(report.context.clone());
            report.request.width=panel_measurement_width(report.request.width);
            if let Some(body)=&mut report.body {body.actual_width=panel_measurement_width(body.actual_width);}
            let panel=identity.panel;
            if let Some(widths)=report.tab_widths {
                cache.tabs.retain(|entry|entry.panel!=panel||entry.key!=identity.tab||!entry.context.same_metrics(&report.context));
                cache.tabs.push(MeasuredTab {panel,key:identity.tab.clone(),context:report.context.clone(),widths});
                if cache.tabs.len()>192 {cache.tabs.remove(0);}
            }
            if let Some(body)=report.body {
                let previous=cache.bodies.iter().position(|entry|entry.panel==panel&&entry.key==identity.body
                    &&entry.width==report.request.width
                    &&entry.context.same_metrics(&report.context));
                if let Some(index)=previous {cache.bodies.remove(index);}
                cache.bodies.push(MeasuredBody {panel,key:identity.body.clone(),context:report.context,
                    width:report.request.width,body,verified:true});
                if cache.bodies.iter().filter(|entry|entry.panel==panel).count()>8 {
                    let first=cache.bodies.iter().position(|entry|entry.panel==panel).unwrap();cache.bodies.remove(first);
                }
                if cache.bodies.len()>192 {cache.bodies.remove(0);}
            }
        }
        Ok(cache)
    }
    pub fn request(&self,identity:&PanelMeasurementIdentity,width:f32)->PanelMeasurementRequest {
        let mut request=PanelMeasurementRequest {identity:identity.clone(),width:panel_measurement_width(width),
            tab_measured:false,body_measured:false};
        request.tab_measured = self.tab(&request).is_some();
        request.body_measured = identity.height_for_width.is_some() || self.body_entry(&request, Some(request.width))
            .is_some_and(|entry| identity.cacheable || entry.verified);
        request
    }
    fn tab(&self,request:&PanelMeasurementRequest)->Option<[f32;2]> {
        let context=self.context.as_ref()?;
        let identity=self.identities.iter().find(|identity|identity.panel==request.identity.panel)?;
        if identity.tab!=request.identity.tab {return None;}
        Some(self.tabs.iter().rev().find(|entry|entry.panel==request.identity.panel
            &&entry.key==request.identity.tab&&entry.context.same_metrics(context))?.widths)
    }
    fn body_entry(&self,request:&PanelMeasurementRequest,width:Option<f32>)->Option<&MeasuredBody> {
        let context=self.context.as_ref()?;
        let identity=self.identities.iter().find(|identity|identity.panel==request.identity.panel)?;
        if identity.body!=request.identity.body {return None;}
        self.bodies.iter().rev().find(|entry|entry.panel==request.identity.panel
            &&entry.key==request.identity.body&&width.is_none_or(|width|entry.width==width)
            &&entry.context.same_metrics(context))
    }
    pub fn has_report(&self, measurement: &PanelMeasurement) -> bool {
        measurement.tab_widths[0] > 0. || self.identities.iter().find(|id| id.panel == measurement.panel)
            .is_some_and(|id| self.bodies.iter().any(|entry| entry.panel == id.panel && entry.key == id.body))
    }
    pub fn project(&self,requests:&[PanelMeasurementRequest])->Vec<PanelMeasurement> {
        requests.iter().filter_map(|request| {
            let tab = self.tab(request);
            let exact = self.body_entry(request, Some(request.width));
            let (content_height, minimum_height, scroll) = if let Some(size) = request.identity.height_for_width {
                let height = size.measure(request.width);
                let natural = exact.map_or(height.natural, |entry| entry.body.content_height);
                (natural, Some(height.minimum.min(natural)), None)
            } else if let Some(entry) = exact.or_else(|| self.body_entry(request, None)) {
                (entry.body.content_height, None, entry.body.scroll)
            } else if tab.is_some() {
                (0., None, None)
            } else {
                return None;
            };
            Some(PanelMeasurement { panel: request.identity.panel, tab_widths: tab.unwrap_or([0.; 2]),
                content_height, minimum_height, scroll })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cache()->PanelMeasurementCache {
        PanelMeasurementCache {identities:vec![PanelMeasurementIdentity {panel:Panel::Histogram,tab:"tab".into(),body:"scope".into(),cacheable:true,height_for_width:None}],..Default::default()}
    }
    fn request(cache:&PanelMeasurementCache,width:f32)->PanelMeasurementRequest {cache.request(&cache.identities[0],width)}
    fn report(cache:&PanelMeasurementCache,width:f32,height:f32)->PanelMeasurementReport {
        PanelMeasurementReport {request:request(cache,width),context:PanelMetricContext {layout_grid:0.,generation:1,scale:1.25,text_scale:1.,style:"native".into()},
            tab_widths:Some([110.,36.]),body:Some(PanelBodyMeasurement {actual_width:width,content_height:height,scroll:None})}
    }
    #[test]
    fn layout_grid_changes_require_a_new_valid_metric_generation() {
        let context=report(&cache(),200.,300.).context;
        let cache=cache().with_context(context.clone()).unwrap();
        for grid in [-1.,1./2048.,17.,f32::NAN,f32::INFINITY] {
            assert!(cache.with_context(PanelMetricContext {generation:2,layout_grid:grid,..context.clone()}).is_err());
        }
        assert!(cache.with_context(PanelMetricContext {layout_grid:1.,..context.clone()}).is_err());
        for generation in [0,9_007_199_254_740_992] {
            assert!(cache.with_context(PanelMetricContext {generation,layout_grid:1.,..context.clone()}).is_err());
        }
        assert_eq!(cache.with_context(PanelMetricContext {generation:2,layout_grid:1.,..context}).unwrap().context.unwrap().layout_grid,1.);
    }
    #[test]
    fn native_layout_grid_matches_fractional_group_edges_and_body_requests() {
        let viewport=[1600.,1000.];
        for (x,width) in [(400.,281.75),(400.375,281.375)] {
            let mut layout=crate::WorkspacePreset::Photographer.layout(crate::Platform::Gtk);
            layout.move_panel(viewport,Panel::Histogram,crate::DockTarget::Float {position:[x,180.]}).unwrap();
            let group=layout.panel_group(Panel::Histogram).unwrap();
            let floating=layout.floating.iter_mut().find(|floating|floating.root.id()==group).unwrap();
            floating.position=[x,180.];
            floating.width=width;
            let context:PanelMetricContext=serde_json::from_value(serde_json::json!({
                "generation":1,"scale":2,"text_scale":1,"style":"native","layout_grid":1
            })).unwrap();
            let input=crate::LayoutResolveInput::new(&layout,None).with_cache(cache().with_context(context.clone()).unwrap());
            let resolved=input.resolve(viewport);
            let group=resolved.groups.iter().find(|group|group.panels.contains(&Panel::Histogram)).unwrap();
            let expected=(x+width).round()-x.round();
            assert_eq!(group.bounds.x,x.round());
            assert_eq!(group.bounds.width,expected);
            let requests = input.panel_measurement_requests(viewport, &context).unwrap();
            let batch = PanelMeasurementBatch::measure(context, requests, |panel, width| {
                assert_eq!((panel, width), (Panel::Histogram, expected));
                Some(PanelBodyMeasurement { actual_width: width, content_height: 300., scroll: None })
            }, |_| Some([110., 36.]));
            let resolved=input.with_panel_measurements(batch).unwrap().resolve(viewport);
            assert!(resolved.measurement_requests.iter().find(|request|request.identity.panel==Panel::Histogram).unwrap().body_measured);
            let roundtrip:crate::LayoutResolveInput=serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap();
            assert_eq!(serde_json::to_value(roundtrip.resolve(viewport)).unwrap(),serde_json::to_value(input.resolve(viewport)).unwrap());
        }
    }

    #[test]
    fn projected_color_height_handles_hdr_constraints_and_manual_floats() {
        use crate::{ColorPanelLayout, DockTarget, LayoutResolveInput, Platform, WorkspacePreset, PANEL_CONTENT_INSET};
        let vp = [1440., 1000.];
        let inset = 2. * PANEL_CONTENT_INSET;
        for hdr in [false, true] {
            let mut layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
            let context = report(&cache(), 200., 300.).context;
            let mut cache = cache().with_context(context).unwrap();
            cache.identities[0].panel = Panel::Color;
            cache.identities[0].height_for_width = Some(PanelHeightForWidth::ColorWheel { hdr });
            let docked = |layout: &crate::DockLayout, viewport| LayoutResolveInput::new(layout, None)
                .with_cache(cache.clone()).resolve(viewport).groups.into_iter().find(|g| g.panels.contains(&Panel::Color)).unwrap();
            let full = docked(&layout, vp);
            let short = docked(&layout, [vp[0], 360.]);
            assert!(short.body().height < full.body().height);
            layout.select_tab(full.id, Panel::Palettes).unwrap();
            assert_eq!(docked(&layout, vp).body(), full.body());

            layout.move_panel(vp, Panel::Color, DockTarget::Float { position: [600., 200.] }).unwrap();
            for width in [242., 320., 180.] {
                layout.floating[0].width = width;
                for manual in [None, Some(175.)] {
                    layout.floating[0].height = manual;
                    let input = LayoutResolveInput::new(&layout, None).with_cache(cache.clone());
                    let resolved = input.resolve(vp);
                    let group = resolved.groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap();
                    let intrinsic = |w| ColorPanelLayout::fit(w, None, 0., hdr).unwrap().height.ceil() + inset;
                    assert_eq!(group.min_body_height, intrinsic(128.));
                    assert_eq!(group.body().height, manual.map_or(intrinsic(group.bounds.width - inset), |height| height - crate::TAB_BAR_HEIGHT));
                }
            }
        }
    }

    #[test]
    fn zero_width_allocations_defer_measurements_until_the_panel_can_be_measured() {
        let mut layout=crate::DockLayout::editor_default();
        layout.bands=vec![crate::DockBand {id:1,edge:crate::Edge::Left,extent:206.,alignment:None,
            root:crate::DockNode::Tabs {id:2,panels:vec![Panel::Commands],active:Panel::Commands,tab_style:Default::default()}}];
        layout.validate().unwrap();
        for scale in [1.5,2.] {
            let mut cache=cache();cache.identities.push(cache.identities[0].clone());cache.identities[0].panel=Panel::Commands;
            assert_eq!(cache.with_reports(vec![report(&cache,0.,0.)]).unwrap_err(),"Invalid panel measurement");
            let mut measured=report(&cache,200.,0.);measured.context.scale=scale;
            let context=measured.context.clone();
            let cache=cache.accept(PanelMeasurementBatch {context:context.clone(),reports:vec![measured]}).unwrap();
            let mut input=crate::LayoutResolveInput::new(&layout,None).with_cache(cache.clone());
            for (width,allocated,offered) in [
                (18.,0.,None),
                (18.+1./256.,1./256.,None),
                (18.+1./64.,1./64.,Some((1./64.,false))),
                (800.,200.,Some((200.,true))),
            ] {
                let viewport=[width,352.];let resolved=input.resolve(viewport);
                assert_eq!(resolved.groups.iter().find(|group|group.active==Panel::Commands).unwrap().bounds.width,allocated);
                let pending=resolved.measurement_requests.iter().find(|request|request.identity.panel==Panel::Commands);
                assert_eq!(pending.map(|request|(request.width,request.body_measured)),offered);
                assert!(pending.is_none_or(|request|request.tab_measured));
                assert!(resolved.measurement_requests.iter().all(|request|request.width>0.));
                assert_eq!(resolved.measurement_requests.iter().find(|request|request.identity.panel==Panel::Histogram).unwrap().width,
                    Panel::Histogram.default_width(width));
                let projected=input.measured_layout(viewport).measurements;
                let commands=projected.iter().find(|measurement|measurement.panel==Panel::Commands).unwrap();
                assert_eq!((commands.tab_widths,commands.content_height),([110.,36.],0.));
                let roundtrip:crate::LayoutResolveInput=serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap();
                assert_eq!(serde_json::to_value(roundtrip.resolve(viewport)).unwrap(),serde_json::to_value(&resolved).unwrap());
                let reports=resolved.measurement_requests.into_iter().map(|request| {
                    let mut measured=report(&cache,request.width,0.);measured.request=request;measured.context=context.clone();measured
                }).collect();
                input=input.with_panel_measurements(PanelMeasurementBatch {context:context.clone(),reports}).unwrap();
            }
        }
    }
    #[test]
    fn width_changes_select_only_matching_body_facts_and_keep_tabs() {
        let cache=cache();let cache=cache.with_reports(vec![report(&cache,200.,600.)]).unwrap();
        let different=request(&cache,300.);
        assert!(different.tab_measured);assert!(!different.body_measured);
        assert_eq!(cache.project(&[different])[0].content_height,600.);
        let cache=cache.with_reports(vec![report(&cache,300.,450.)]).unwrap();
        assert_eq!(cache.project(&[request(&cache,300.)])[0].content_height,450.);
        assert_eq!(cache.project(&[request(&cache,200.)])[0].content_height,600.);
        let late=report(&cache,200.,610.);let cache=cache.with_reports(vec![late]).unwrap();
        assert_eq!(cache.project(&[request(&cache,300.)])[0].content_height,450.);
    }
    #[test]
    fn continuous_width_changes_keep_the_last_body_until_remeasured() {
        let mut cache=cache();cache.identities[0].panel=Panel::Color;
        cache=cache.with_reports(vec![report(&cache,280.,244.)]).unwrap();
        let mut heights=vec![244.];
        for width in (200..280).rev().map(|width|width as f32) {
            let pending=request(&cache,width);
            assert!(!pending.body_measured);
            let projected=cache.project(&[pending]);
            assert_eq!(projected[0].content_height,*heights.last().unwrap());
            heights.push(projected[0].content_height);
            cache=cache.with_reports(vec![report(&cache,width,width-36.)]).unwrap();
            heights.push(cache.project(&[request(&cache,width)])[0].content_height);
        }
        assert!(heights.iter().all(|height|*height>0.));
        assert!(heights.windows(2).all(|pair|pair[1]<=pair[0]));
    }
    #[test]
    fn content_and_metric_changes_invalidate_without_retagging_old_facts() {
        let cache=cache();let old=report(&cache,200.,600.);let mut cache=cache.with_reports(vec![old.clone()]).unwrap();
        cache.identities[0].body="new schema".into();
        let cache=cache.with_reports(vec![old]).unwrap();
        assert!(!request(&cache,200.).body_measured);assert!(request(&cache,200.).tab_measured);
        let mut fresh=report(&cache,200.,500.);fresh.context.generation=2;fresh.context.text_scale=1.5;
        let cache=cache.with_context(fresh.context.clone()).unwrap().with_reports(vec![fresh]).unwrap();
        let old=report(&cache,200.,600.);let cache=cache.with_reports(vec![old]).unwrap();
        assert_eq!(cache.project(&[request(&cache,200.)])[0].content_height,500.);
        assert_eq!(cache.context.unwrap().text_scale,1.5);
    }
    #[test]
    fn width_tolerance_keeps_independent_tabs_and_previous_valid_bodies() {
        let cache=cache();let mut measured=report(&cache,200.,600.);measured.context.scale=2.;
        let cache=cache.with_reports(vec![measured.clone()]).unwrap();
        for (actual_width,expected) in [(0.,600.),(196.,600.),(200.5,620.),(200.515_63,600.)] {
            let mut next=measured.clone();next.tab_widths=Some([120.,36.]);
            next.body=Some(PanelBodyMeasurement {actual_width,content_height:620.,scroll:None});
            let updated=cache.with_reports(vec![next.clone()]).unwrap().with_reports(vec![next]).unwrap();
            let projected=updated.project(&[request(&updated,200.)]);
            assert_eq!(projected[0].content_height,expected);assert_eq!(projected[0].tab_widths,[120.,36.]);
        }
    }
    #[test]
    fn invalid_reports_are_transactional_and_cache_is_bounded() {
        let cache=cache();let mut bad=report(&cache,200.,600.);bad.body.as_mut().unwrap().actual_width=f32::NAN;
        assert!(cache.with_reports(vec![report(&cache,200.,600.),bad]).is_err());
        assert!(cache.context.is_none());assert!(cache.bodies.is_empty());
        let mut cache=cache;
        for width in 200..220 {cache=cache.with_reports(vec![report(&cache,width as f32,600.)]).unwrap();}
        assert_eq!(cache.bodies.len(),8);assert!(!request(&cache,200.).body_measured);assert!(request(&cache,219.).body_measured);
    }
    #[test]
    fn current_host_metrics_select_geometry_before_any_new_report() {
        let cache=cache();let cache=cache.with_reports(vec![report(&cache,200.,600.)]).unwrap();
        let current=PanelMetricContext {layout_grid:0.,generation:2,scale:1.25,text_scale:1.5,style:"native".into()};
        let cache=cache.with_context(current).unwrap();
        assert!(!request(&cache,200.).body_measured);assert!(!request(&cache,200.).tab_measured);
        let old=report(&cache,200.,600.);let cache=cache.with_reports(vec![old]).unwrap();
        assert_eq!(cache.context.as_ref().unwrap().text_scale,1.5);
        assert!(!request(&cache,200.).body_measured);
    }
    #[test]
    fn workspace_widths_are_final_on_first_resolve_and_late_reports_cannot_reflow_them() {
        use crate::{DockTarget,LayoutResolveInput,Platform,WorkspacePreset};
        let viewport=[1800.,1400.];
        let mut a=WorkspacePreset::Photographer.layout(Platform::Windows);
        a.open_default_columns(Platform::Windows);
        a.move_panel(viewport,Panel::Histogram,DockTarget::Float {position:[600.,200.]}).unwrap();
        let floating=a.floating.iter_mut().find(|group|group.root.group_for(Panel::Histogram).is_some()).unwrap();
        floating.width=280.;floating.height=None;
        let mut b=a.clone();b.floating.iter_mut().find(|group|group.root.group_for(Panel::Histogram).is_some()).unwrap().width=420.;
        let input=|layout:&crate::DockLayout,cache:PanelMeasurementCache|LayoutResolveInput::new(layout,None).with_cache(cache).resolve(viewport);
        let cache=cache();
        let request_a=input(&a,cache.clone()).measurement_requests.into_iter().find(|request|request.identity.panel==Panel::Histogram).unwrap();
        let mut measured_a=report(&cache,request_a.width,500.);measured_a.request=request_a;
        let cache=cache.accept(PanelMeasurementBatch {context:measured_a.context.clone(),reports:vec![measured_a.clone()]}).unwrap();
        a.measurements=cache.project(&input(&a,cache.clone()).measurement_requests);
        b.adopt_runtime(&a);assert!(b.measurements.is_empty());
        let request_b=input(&b,cache.clone()).measurement_requests.into_iter().find(|request|request.identity.panel==Panel::Histogram).unwrap();
        assert_ne!(measured_a.request.width,request_b.width);assert!(!request_b.body_measured);
        let mut measured_b=report(&cache,request_b.width,260.);measured_b.request=request_b;
        let cache=cache.accept(PanelMeasurementBatch {context:measured_b.context.clone(),reports:vec![measured_b.clone()]}).unwrap();
        let first_a=input(&a,cache.clone());let first_b=input(&b,cache.clone());
        let bounds=|layout:&crate::ResolvedLayout|layout.groups.iter().find(|group|group.active==Panel::Histogram).unwrap().bounds;
        assert!((bounds(&first_a).height-536.).abs()<0.01);assert!((bounds(&first_b).height-296.).abs()<0.01);
        let cache=cache.accept(PanelMeasurementBatch {context:measured_a.context.clone(),reports:vec![measured_a]}).unwrap();
        assert_eq!(bounds(&input(&b,cache.clone())),bounds(&first_b));
        let cache=cache.accept(PanelMeasurementBatch {context:measured_b.context.clone(),reports:vec![measured_b]}).unwrap();
        assert_eq!(bounds(&input(&a,cache.clone())),bounds(&first_a));
        assert_eq!(bounds(&input(&b,cache.clone())),bounds(&first_b));
        let prepared=LayoutResolveInput::new(&a,None).with_cache(cache);
        let wire=serde_json::to_value(&prepared).unwrap();
        let round_trip:LayoutResolveInput=serde_json::from_value(wire).unwrap();
        assert_eq!(bounds(&round_trip.resolve(viewport)),bounds(&first_a));
        let durable=serde_json::to_value(&a).unwrap();assert!(durable.get("measurements").is_none());assert!(durable.get("cache").is_none());
    }
    #[test]
    fn native_only_content_requires_verification_in_each_publication_without_changing_its_identity() {
        let mut cache=cache();cache.identities[0].cacheable=false;
        let measured=report(&cache,200.,400.);
        let cache=cache.accept(PanelMeasurementBatch {context:measured.context.clone(),reports:vec![measured.clone()]}).unwrap();
        assert!(request(&cache,200.).body_measured);
        let published=cache.for_publication();assert!(!request(&published,200.).body_measured);
        assert_eq!(published.project(&[request(&published,200.)])[0].content_height,400.);
        let verified=published.accept(PanelMeasurementBatch {context:measured.context.clone(),reports:vec![measured]}).unwrap();
        assert!(request(&verified,200.).body_measured);
    }
    #[test]
    fn font_generation_invalidates_even_when_metric_values_are_identical() {
        let cache=cache();let measured=report(&cache,200.,400.);
        let cache=cache.accept(PanelMeasurementBatch {context:measured.context.clone(),reports:vec![measured.clone()]}).unwrap();
        let mut context=measured.context.clone();context.generation+=1;
        let cache=cache.accept(PanelMeasurementBatch {context,reports:vec![measured]}).unwrap();
        assert!(!request(&cache,200.).body_measured);assert!(!request(&cache,200.).tab_measured);
        assert!(cache.project(&[request(&cache,200.)]).is_empty());
    }

    #[test]
    fn fresh_native_measurement_verifies_only_its_own_width_in_the_publication() {
        let mut cache=cache();cache.identities[0].cacheable=false;
        for width in [200.,300.] {
            let measured=report(&cache,width,400.);
            cache=cache.accept(PanelMeasurementBatch {context:measured.context.clone(),reports:vec![measured]}).unwrap();
        }
        let cache=cache.for_publication();let measured=report(&cache,200.,450.);
        let cache=cache.accept(PanelMeasurementBatch {context:measured.context.clone(),reports:vec![measured]}).unwrap();
        assert!(request(&cache,200.).body_measured);assert!(!request(&cache,300.).body_measured);
    }

}
