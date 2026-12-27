use crate::*;
use serde::Serialize;
use std::io::Write;
use layer_core::package::HashWriter;

fn write(out:&mut Vec<u8>,value:&impl Serialize) {serde_json::to_writer(out,value).unwrap();}
fn key(parts:impl FnOnce(&mut Vec<u8>))->String {
    let mut bytes=Vec::with_capacity(1024);parts(&mut bytes);
    let mut hash=HashWriter::default();hash.write_all(&bytes).unwrap();hash.hex()
}
fn setting(value:&ToolSetting)->impl Serialize+'_ {(value.id,&value.label,value.group_id,&value.group,&value.numeric,value.preview)}
fn tool_items(items:&[ToolSetItem])->impl Serialize+'_ {items.iter().map(|item|(&item.label,item.icon,item.preview.is_some())).collect::<Vec<_>>()}
fn tools(value:&ToolSetView)->impl Serialize+'_ {(tool_items(&value.groups),tool_items(&value.subtools))}
fn property(value:&PropertyControl)->impl Serialize+'_ {
    let curve=value.curve.as_ref().map(|curve|(curve.coordinate_readouts,curve.control_polygon,&curve.numeric,&curve.domain,&curve.help,&curve.reset_label,
        curve.axes.iter().map(|axis|&axis.label).collect::<Vec<_>>()));
    let gradient=value.gradient.as_ref().map(|gradient|(&gradient.interpolation_label,&gradient.interpolations,&gradient.reverse_label));
    let paper=value.paper.as_ref().map(|paper|(paper.tiles.iter().map(|tile|(&tile.label,tile.actions.len())).collect::<Vec<_>>(),paper.import.is_some()));
    (&value.key,&value.label,&value.page,&value.section,&value.section_id,&value.kind,value.color_action.is_some(),curve,gradient,paper)
}
fn option(out:&mut Vec<u8>,value:&ToolOption) {
    match value {
        ToolOption::Checklist {id,label,items,..}=>write(out,&(id,label,items.iter().map(|item|&item.label).collect::<Vec<_>>())),
        ToolOption::Numeric(value)=>write(out,&setting(value)),
        ToolOption::Range {id,label,bounds}=>write(out,&(id,label,bounds.iter().map(setting).collect::<Vec<_>>())),
        ToolOption::Gradient(value)=>write(out,&property(value)),
        ToolOption::Property { layer, epoch, trial_serial, control, .. } => write(out, &(layer, epoch, trial_serial, property(control))),
        ToolOption::Levels(model) => {
            write(out, &(
                model.layer,
                model.epoch,
                model.trial_serial,
                model.markers().map(|m| (&m.key, &m.label, m.min, m.max, m.enabled)),
            ));
        }
        ToolOption::Choice {id,label,labeled,segmented,columns,beside,before,heading,items,reset:_}=>
            write(out,&(id,label,labeled,segmented,columns,beside,before,heading,tool_items(items))),
        ToolOption::Action {state,checkable,menu}=>write(out,&(state.id,&state.label,state.icon,checkable,menu.is_some())),
        ToolOption::Button {id,item,..}=>write(out,&(id,&item.label,item.icon)),
    }
}
fn scope(value:&HistogramView)->impl Serialize+'_ {(&value.sources,&value.channels,&value.labels)}
fn body(out:&mut Vec<u8>,state:&UiState,panel:Panel) {
    match panel {
        Panel::Brushes|Panel::BrushSets|Panel::SculptSets|Panel::Tools=>write(out,&(tools(state.tool_panel(panel)),
            state.tool_extra.iter().any(|extra|matches!(extra,ToolOption::Choice {id:"tonal-tones",..})))),
        Panel::ToolSettings=>{
            write(out,&(state.layer_tools.tool.picks_color(),state.color_picker.calibrating,state.color_picker.can_sample_layer,
                &state.color_picker.sample_sizes,state.tool_settings.iter().map(setting).collect::<Vec<_>>(),&state.tool_actions));
            state.tool_extra.iter().for_each(|extra|option(out,extra));
        },
        Panel::Color=>write(out,&state.display_colors().has_hdr_picker()),
        Panel::Palettes=>write(out,&(state.color_library.palettes.iter().find(|p|p.id==state.color_library.active).map(|p|p.swatches.len()),
            state.display_colors().hdr_intensity()!=0.)),
        Panel::Layers=>write(out,&(state.layers.iter().map(|layer|(&layer.label,layer.depth,layer.collapsed,!layer.description.is_empty())).collect::<Vec<_>>(),
            state.layer_tools.add_paper.is_some(),state.layer_tools.footer.iter().map(|slot|(&slot.button,slot.min_width,&slot.item.label)).collect::<Vec<_>>())),
        Panel::Adjustments=>write(out,&(state.adjustments.iter().map(|choice|(&choice.label,&choice.category,&choice.category_label)).collect::<Vec<_>>(),
            state.filter_picker.search.is_some(),&state.filter_picker.empty_label)),
        Panel::FilterTypes=>write(out,&state.filter_categories.iter().map(|category|&category.label).collect::<Vec<_>>()),
        Panel::Properties=>{
            let view=&state.layer_properties;
            write(out,&(&view.title,&view.layer_type,view.add_filter.as_ref().map(|menu|&menu.title),&view.histogram,&view.pages,&view.page,&view.resource_label,
                view.actions.iter().map(|action|(&action.label,&action.icon,&action.group)).collect::<Vec<_>>(),
                view.controls.iter().map(property).collect::<Vec<_>>()))
        },
        Panel::Navigator=>write(out,&state.tabs.first().map(|tab|(tab.width,tab.height))),
        Panel::Histogram=>write(out,&scope(&state.histogram)),Panel::Waveform=>write(out,&scope(&state.waveform)),
        Panel::Proof=>write(out,&(&state.soft_proof,state.preview_sdr,state.display_colors().has_hdr_picker())),
        Panel::Toolbar|Panel::Commands|Panel::Sizes|Panel::Stats|Panel::CustomToolbar(_)|Panel::QuickMenuToolbar(_)=>{},
    }
}
fn panel_identity(state:&UiState,panel:&PanelConfig)->PanelMeasurementIdentity {
    let style=(state.theme,state.localization.language());
    let tab=key(|out|write(out,&(panel.title_localized(&state.localization),panel.icon(),style)));
    let body=key(|out|{write(out,&(&panel.content,panel.tile_style,style));body(out,state,panel.id)});
    let height_for_width = match &panel.content {
        PanelContent::Controls { visible } if visible.as_slice() == [PanelControl::ColorWheel] =>
            Some(PanelHeightForWidth::ColorWheel { hdr: state.display_colors().has_hdr_picker() }),
        _ => None,
    };
    PanelMeasurementIdentity {panel:panel.id,tab,body,cacheable:!matches!(panel.id,Panel::Stats|Panel::Proof),height_for_width}
}
pub(crate) fn identities(state:&UiState)->Vec<PanelMeasurementIdentity> {
    let mut list: Vec<_> = state.workspace.layout.panels.iter().map(|panel| panel_identity(state, panel)).collect();
    if let Some(drawer) = &state.customization.quick_menu {
        let panels = drawer.tabs.as_ref().map_or_else(
            || drawer.columns.iter().flatten().copied().collect::<Vec<_>>(),
            |tabs| tabs.panels.clone(),
        );
        for panel in panels {
            if !list.iter().any(|existing| existing.panel == panel)
                && let Ok(config) = state.workspace.layout.panel(panel)
            {
                list.push(panel_identity(state, config));
            }
        }
    }
    list
}
pub(crate) fn panel_identity_matches(state:&UiState,panel:&PanelConfig,prev:&PanelMeasurementIdentity)->bool {
    panel_identity(state,panel)==*prev
}
pub(crate) fn affects_any_panel(regions: u32) -> bool {
    regions & (regions::BRUSH | regions::DOCUMENT | regions::COMMANDS | regions::HISTOGRAM | regions::SETTINGS) != 0
}

pub(crate) fn panel_affected_by(panel: Panel, regions: u32) -> bool {
    regions & regions::SETTINGS != 0 || match panel {
        Panel::Brushes | Panel::BrushSets | Panel::SculptSets | Panel::Tools | Panel::ToolSettings => {
            regions & regions::BRUSH != 0
        }
        Panel::Color | Panel::Palettes => regions & (regions::BRUSH | regions::DOCUMENT) != 0,
        Panel::Layers | Panel::Properties | Panel::Navigator | Panel::Proof => {
            regions & regions::DOCUMENT != 0
        }
        Panel::Histogram | Panel::Waveform => regions & (regions::DOCUMENT | regions::HISTOGRAM) != 0,
        Panel::Adjustments | Panel::FilterTypes => regions & (regions::COMMANDS | regions::DOCUMENT) != 0,
        Panel::Toolbar | Panel::Commands | Panel::Sizes | Panel::Stats | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state()->UiState {*crate::session::test_support::session(Platform::Windows).state}
    fn identity(state:&UiState,panel:Panel)->PanelMeasurementIdentity {identities(state).into_iter().find(|identity|identity.panel==panel).unwrap()}
    #[test]
    fn color_and_numeric_edits_preserve_every_panel_measurement_identity() {
        for platform in Platform::ALL {
            let mut session=crate::session::test_support::session(platform);
            let initial=identities(session.state());
            for action in [
                UiAction::SetColor {rgba:[0.8,0.2,0.4,1.]},
                UiAction::SetColor {rgba:[0.2,0.7,0.3,1.]},
                UiAction::SetBrushSize {value:32.},
                UiAction::SetBrushOpacity {value:0.25},
                UiAction::SetBrushStrength {value:0.5},
            ] {
                session.dispatch(action).unwrap();
                for (before,after) in initial.iter().zip(identities(session.state())) {
                    assert_eq!(*before,after,"{platform:?} panel {:?}",before.panel);
                }
            }
            session.dispatch(UiAction::SetLayerOpacity {id:None,opacity:0.5}).unwrap();
            let described=identities(session.state());
            assert_ne!(identity(session.state(),Panel::Layers).body,initial.iter().find(|key|key.panel==Panel::Layers).unwrap().body);
            session.dispatch(UiAction::SetLayerOpacity {id:None,opacity:0.75}).unwrap();
            assert_eq!(described,identities(session.state()));
            session.dispatch(UiAction::SetLayerOpacity {id:None,opacity:1.}).unwrap();
            assert_eq!(initial,identities(session.state()));
        }
    }
    #[test]
    fn declared_color_height_requires_the_wheel_to_own_the_body() {
        let mut session = crate::session::test_support::session(Platform::Windows);
        let panel = Panel::Color;
        assert_eq!(identity(session.state(), panel).height_for_width, Some(PanelHeightForWidth::ColorWheel { hdr: false }));
        session.state.colors.set_document_depth(layer_core::color::SampleDepth::F16).unwrap();
        assert_eq!(identity(session.state(), panel).height_for_width, Some(PanelHeightForWidth::ColorWheel { hdr: true }));
        for visible in [vec![], vec![PanelControl::ColorWheel, PanelControl::BrushSize]] {
            session.mutate_session(|m| m.workspace.layout.panel_mut(panel).unwrap().content = PanelContent::Controls { visible }).unwrap();
            assert_eq!(identity(session.state(), panel).height_for_width, None);
        }
    }

    #[test]
    fn palette_detail_keys_track_hdr_suffix_presence_without_hashing_values() {
        let mut state=state();
        state.colors.set_document_depth(layer_core::color::SampleDepth::F32).unwrap();
        let initial=identity(&state,Panel::Palettes);
        assert!(initial.cacheable);
        state.colors.apply(ColorAction::HdrIntensity {stops:1.}).unwrap();
        let hdr=identity(&state,Panel::Palettes);
        assert_ne!(initial.body,hdr.body);
        state.colors.apply(ColorAction::HdrIntensity {stops:2.}).unwrap();
        assert_eq!(hdr,identity(&state,Panel::Palettes));
        state.colors.apply(ColorAction::HdrIntensity {stops:0.}).unwrap();
        assert_eq!(initial,identity(&state,Panel::Palettes));
    }
    #[test]
    fn numeric_and_scope_publications_keep_intrinsic_keys_but_copy_and_rows_change_them() {
        let mut state=state();let initial=identities(&state);
        state.revision+=100;state.brush.diameter+=12.;state.brush.opacity=0.25;
        state.histogram.captured_time=Some(12.);state.histogram.status="Updating".into();
        state.histogram.description="new accessibility description".into();state.histogram.range="new range".into();
        state.histogram.axis=["-12 EV".into(),"24 EV".into()];state.waveform.axis=["0".into(),"10000".into()];
        assert_eq!(initial,identities(&state));
        let before=identity(&state,Panel::Layers);state.layers.push(state.layers[0].clone());
        assert_ne!(before.body,identity(&state,Panel::Layers).body);assert_eq!(before.tab,identity(&state,Panel::Layers).tab);
        let before=identity(&state,Panel::Histogram);state.histogram.labels.push("A wrapping checkbox label".into());
        assert_ne!(before.body,identity(&state,Panel::Histogram).body);
        let before=identity(&state,Panel::Color);state.theme=if state.theme==Theme::Dark {Theme::Light}else{Theme::Dark};
        assert_ne!(before,identity(&state,Panel::Color));
        let before=identity(&state,Panel::Color);
        state.localization=Localizer::shared(*UiLanguage::ALL.iter().find(|language|**language!=state.localization.language()).unwrap());
        assert_ne!(before,identity(&state,Panel::Color));
    }
    #[test]
    fn property_section_identity_changes_height_key_even_with_equal_heading_text() {
        use layer_core::{EffectValue,ResourceLabel};
        let mut state=state();
        let mut control=PropertyControl {curve:None,gradient:None,paper:None,page:None,plot:Vec::new(),key:"example".into(),label:"Visible".into(),section:None,section_id:None,kind:PropertyKind::Toggle,value:EffectValue::Toggle(false),default:EffectValue::Toggle(false),modified:false,color_action:None,disabled:false};
        control.section=Some("Same heading".into());control.section_id=Some(ResourceLabel::Literal("section-a".into()));
        state.layer_properties.controls=vec![control];let before=identity(&state,Panel::Properties);
        state.layer_properties.controls[0].section_id=Some(ResourceLabel::Literal("section-b".into()));
        assert_ne!(before.body,identity(&state,Panel::Properties).body);
        let before=identity(&state,Panel::Properties);state.layer_properties.controls[0].value=EffectValue::Toggle(true);
        assert_eq!(before.body,identity(&state,Panel::Properties).body);
    }
    #[test]
    fn identity_matcher_matches_full_identities_and_skips_unpresented_panels() {
        let mut session = crate::session::test_support::session(Platform::Gtk);
        session.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        }).unwrap();
        let all = identities(session.state());
        for panel in &session.state().workspace.layout.panels {
            let prev = all.iter().find(|id| id.panel == panel.id).unwrap();
            assert!(panel_identity_matches(session.state(), panel, prev));
        }
        let ctx = PanelMetricContext { generation: 1, scale: 1.0, layout_grid: 1.0, text_scale: 1.0, style: "test".into() };
        let reqs = session.layout_resolve_input().panel_measurement_requests([1400.0, 900.0], &ctx).unwrap();
        let reports = reqs.into_iter().map(|request| PanelMeasurementReport {
            request,
            context: ctx.clone(),
            tab_widths: Some([80.0, 36.0]),
            body: Some(PanelBodyMeasurement { actual_width: 240.0, content_height: 200.0, scroll: None }),
        }).collect();
        session.dispatch(UiAction::MeasurePanels { measurements: PanelMeasurementBatch { context: ctx, reports } }).unwrap();

        let change = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        assert_eq!(change.regions & regions::LAYOUT, 0, "unpresented Layers must not request layout");

        let layers_id = session.state().workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } })
            .unwrap().id;
        session.dispatch(UiAction::MeasureHeader {
            height: 48.0,
            items: vec![HeaderItemBounds { id: layers_id, bounds: Bounds { x: 900.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
        }).unwrap();
        session.dispatch(UiAction::ActivateHeaderItem { id: layers_id }).unwrap();
        let open_change = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        assert_ne!(open_change.regions & regions::LAYOUT, 0, "open Layers drawer must request layout when layers change");
    }

    #[test]
    fn docked_layout_with_open_collapsed_stack_column_detects_changes_without_looping() {
        let mut layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
        layout.open_default_columns(Platform::Gtk);
        assert!(
            layout.column_stacks.iter().any(|s| s.open_column.is_some() && layout.is_collapsed(s.column)),
            "Illustrator preset with open default columns must have an open collapsed stack column",
        );
        let mut session = crate::session::test_support::session(Platform::Gtk);
        session.set_viewport([1400.0, 900.0], [1400, 900]).unwrap();
        session.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout, ..WorkspaceState::default() }),
        }).unwrap();
        let ctx = PanelMetricContext { generation: 1, scale: 1.0, layout_grid: 1.0, text_scale: 1.0, style: "test".into() };
        let reqs = session.layout_resolve_input().panel_measurement_requests([1400.0, 900.0], &ctx).unwrap();
        let reports = reqs.into_iter().map(|request| PanelMeasurementReport {
            request,
            context: ctx.clone(),
            tab_widths: Some([80.0, 36.0]),
            body: Some(PanelBodyMeasurement { actual_width: 240.0, content_height: 200.0, scroll: None }),
        }).collect();
        session.dispatch(UiAction::MeasurePanels { measurements: PanelMeasurementBatch { context: ctx, reports } }).unwrap();

        let described = session.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.5 }).unwrap();
        assert_ne!(described.regions & regions::LAYOUT, 0, "visible Layers in open collapsed stack must request layout when description appears");
        let steady = session.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.75 }).unwrap();
        assert_eq!(steady.regions & regions::LAYOUT, 0, "steady Layers identity must not request layout");
    }
}
