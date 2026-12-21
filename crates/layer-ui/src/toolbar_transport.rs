//! Stateless toolbar presentation queries shared by browser and native hosts.
//! Measurements are native; fitting, numeric formatting and icons stay here.
use crate::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolbarUiRequest {
    Metrics,
    ToolSetPresentation { panel: Panel, sets_column: bool, actions: Vec<UiAction> },
    ToolSetColumns { width: f32, natural: Vec<f32>, rows: bool },
    ToolPreview { width: f32, caption: f32 },
    BrushSizeTile { label: [f32; 2] },
    NoticeLayout {
        text: f32,
        content: f32,
        actions: f32,
        gap: f32,
        min_text_width: f32,
    },
    SliderPreview {
        control: ToolbarControl,
        style: TileStyle,
        value: f32,
        length: f32,
        extent: f32,
        view_scale: f32,
    },
    SliderBookmarkValue {
        control: ToolbarControl,
        values: Vec<f32>,
        position: f64,
        travel: f64,
    },
    OptionsLayout {
        width: f32,
        height: f32,
        axis: Axis,
        sizes: Vec<[f32; 2]>,
        button: [f32; 2],
        gap: f32,
    },
    SliderLayout {
        width: f32,
        height: f32,
        axis: Axis,
        style: TileStyle,
        slider_style: ToolbarSliderStyle,
        #[serde(default = "slider_grip")]
        grip: bool,
    },
    SliderDragging { moved: bool, delta: [f32; 2] },
    SliderPaint,
    SliderScale { cross: f32 },
    SliderStretch { geometry: ToolbarSliderStretch, point: [f32; 2] },
    SliderPlacement { handle: Bounds, strip: Bounds, viewport: Bounds, axis: Axis, side: f32 },
    SliderReadout {
        style: TileStyle,
        axis: Axis,
        control: NumericControl,
        value: f64,
    },
    SliderSpec {
        control: ToolbarControl,
    },
    NumericInfo {
        id: String,
        control: NumericControl,
        compact: bool,
        units: bool,
    },
    Number {
        request: NumericRequest,
        compact: bool,
        units: bool,
    },
    Style {
        style: TileStyle,
    },
    ChoiceStyle {
        labeled: bool,
        #[serde(default)]
        style: TileStyle,
    },
    DrawerSourceCorners {
        anchor: Bounds,
        direction: Edge,
        container: Bounds,
    },
}

fn slider_grip() -> bool { true }

pub fn toolbar_number(request: NumericRequest, compact: bool, units: bool) -> Result<NumericValue, NumericError> {
    let control = &request.control;
    let mut result = control.resolve(request.value, request.operation)?;
    if compact {
        result.text = if units { control.compact_text(result.value) } else { control.compact_value(result.value) };
    }
    Ok(result)
}

pub fn toolbar_metrics() -> serde_json::Value {
    serde_json::json!({
        "surface_radius": SURFACE_RADIUS,
        "panel": PANEL_CONTROL_METRICS,
        "layer_edge_inset": LAYER_EDGE_INSET,
        "divider": {"size": TOOLBAR_DIVIDER_SIZE, "length": DIVIDER_LENGTH, "inset": TOOLBAR_DIVIDER_INSET},
    })
}

pub fn toolbar_ui(request: ToolbarUiRequest, localizer: &Localizer) -> Result<serde_json::Value, String> {
    use serde_json::json;
    Ok(match request {
        ToolbarUiRequest::Metrics => toolbar_metrics(),
        ToolbarUiRequest::ToolSetPresentation { panel, sets_column, actions } => json!(crate::tools::ToolSetPresentationMetrics::new(panel, sets_column, actions.iter())),
        ToolbarUiRequest::ToolSetColumns { width, natural, rows } => json!(tool_set_columns(width, &natural, rows)),
        ToolbarUiRequest::ToolPreview { width, caption } => json!({
            "heights": TOOL_PREVIEW_METRICS.heights(caption), "bounds": TOOL_PREVIEW_METRICS.layout(width, TOOL_PREVIEW_METRICS.heights(caption)[1], caption),
        }),
        ToolbarUiRequest::BrushSizeTile { label } => json!(brush_size_tile(label)),
        ToolbarUiRequest::NoticeLayout { text, content, actions, gap, min_text_width } => {
            json!({"beside": NoticePlacement { min_text_width, ..NoticePlacement::default() }.actions_beside(text, content, actions, gap)})
        }
        ToolbarUiRequest::SliderPreview {
            control,
            style,
            value,
            length,
            extent,
            view_scale,
        } => json!(slider_preview_layout(
            control, style, value, length, extent, view_scale, localizer
        )?),
        ToolbarUiRequest::SliderBookmarkValue {
            control,
            values,
            position,
            travel,
        } => json!(slider_bookmark_value(
            control, &values, position, travel, localizer
        )?),
        ToolbarUiRequest::OptionsLayout {
            width,
            height,
            axis,
            sizes,
            button,
            gap,
        } => {
            json!(tool_options_layout(
                width, height, axis, &sizes, button, gap
            ))
        }
        ToolbarUiRequest::SliderLayout {
            width,
            height,
            axis,
            style,
            slider_style,
            grip,
        } => {
            json!(toolbar_slider_styled_layout(width, height, axis, style, slider_style, grip))
        }
        ToolbarUiRequest::SliderDragging { moved, delta } => json!(toolbar_slider_dragging(moved, delta)),
        ToolbarUiRequest::SliderPaint => json!(TOOLBAR_SLIDER_PAINT),
        ToolbarUiRequest::SliderScale { cross } => json!(toolbar_slider_scale(cross)),
        ToolbarUiRequest::SliderStretch { geometry, point } => json!(toolbar_slider_stretch(geometry, point)),
        ToolbarUiRequest::SliderPlacement { handle, strip, viewport, axis, side } => json!(toolbar_slider_preview_placement(handle, strip, viewport, axis, side)),
        ToolbarUiRequest::SliderReadout { style, axis, control, value } => {
            let text = control.compact_value(value);
            json!({"value":text, "unit":control.unit, "metrics":toolbar_slider_readout_metrics(style, axis, &text)})
        }
        ToolbarUiRequest::SliderSpec { control } => {
            json!(control.slider().ok_or("Not a slider")?.numeric())
        }
        ToolbarUiRequest::NumericInfo {
            id,
            mut control,
            compact,
            units,
        } => {
            if !units {
                control.unit.clear();
            }
            json!({"icon": tool_setting_icon(&id), "samples": control.width_samples(compact)})
        }
        ToolbarUiRequest::Number {
            request,
            compact,
            units,
        } => {
            json!(toolbar_number(request, compact, units).map_err(|reason| reason.message(localizer))?)
        }
        ToolbarUiRequest::Style { style } => {
            json!({"size":style.size(), "gap":style.gap(), "icon":style.icon_size(), "labeled":style.label_lines()>0})
        }
        ToolbarUiRequest::ChoiceStyle { labeled, style } => toolbar_ui(
            ToolbarUiRequest::Style {style: tool_choice_style(labeled, style)}, localizer
        )?,
        ToolbarUiRequest::DrawerSourceCorners { anchor, direction, container } => json!(
            DrawerPlacement {tab_presentations:Vec::new(), bounds: anchor, anchor, direction, columns: Vec::new(), tile_scale: None, corner_radius: None }.source_corners(container)
        ),
    })
}

#[test]
fn slider_queries_publish_styled_geometry_and_unit_placement() {
    let localizer = Localizer::shared(UiLanguage::English);
    let control = ToolbarNumericBinding::BrushSize.numeric();
    for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled] {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for value in [24., 99., 100., 430., 2048.] {
                let readout = toolbar_ui(ToolbarUiRequest::SliderReadout { style, axis, control: control.clone(), value }, &localizer).unwrap();
                assert_eq!(readout["value"], control.compact_value(value));
                assert_eq!(readout["unit"], "px");
                assert_eq!(readout["metrics"]["units_below"], axis == Axis::Vertical
                    && (style == TileStyle::Small || (style == TileStyle::Medium && value >= 100.)));
            }
            let slider_style = ToolbarSliderStyle { show_value: true, expand: true };
            let bounds = toolbar_ui(ToolbarUiRequest::SliderLayout { width: 400., height: 400., axis, style, slider_style, grip: true }, &localizer).unwrap();
            assert_eq!(bounds, serde_json::to_value(toolbar_slider_styled_layout(400., 400., axis, style, slider_style, true)).unwrap());
            let fixed = toolbar_ui(ToolbarUiRequest::SliderLayout { width: 150., height: 36., axis, style, slider_style, grip: false }, &localizer).unwrap();
            assert_eq!(fixed["show_value"], false);
            assert_eq!(fixed["track"], serde_json::json!({"x":0.,"y":0.,"width":150.,"height":36.}));
        }
    }
}

#[test]
fn drawer_source_corners_are_a_stateless_toolbar_query() {
    let corners = toolbar_ui(
        serde_json::from_value(serde_json::json!({
            "type": "drawer_source_corners",
            "anchor": {"x": 10., "y": 10., "width": 36., "height": 36.},
            "direction": "bottom",
            "container": {"x": 0., "y": 4., "width": 60., "height": 42.},
        }))
        .unwrap(),
     &Localizer::shared(UiLanguage::English))
    .unwrap();
    assert_eq!(corners, serde_json::json!([false, false, true, true]));
}


#[test]
fn labeled_choices_keep_compact_icons_and_unlabeled_choices_keep_the_workspace_style() {
    let localizer = Localizer::shared(UiLanguage::English);
    let query = |labeled, style| toolbar_ui(serde_json::from_value(serde_json::json!({
        "type":"choice_style", "labeled":labeled, "style":style,
    })).unwrap(), &localizer).unwrap();
    let compact = serde_json::json!({"size":[36.,36.],"gap":2.,"icon":16,"labeled":false});
    for (style, size, gap, icon, labeled) in [
        (TileStyle::Small, [36.,36.], 2., 16, false),
        (TileStyle::Medium, [54.,54.], 2., 24, false),
        (TileStyle::Large, [72.,72.], 4., 32, false),
        (TileStyle::MediumLabeled, [108.,54.], 2., 16, true),
        (TileStyle::Labeled, [108.,72.], 4., 16, true),
    ] {
        assert_eq!(query(true, style), compact);
        assert_eq!(query(false, style), serde_json::json!({"size":size,"gap":gap,"icon":icon,"labeled":labeled}));
    }
    for labeled in [false, true] {
        let request = serde_json::from_value(serde_json::json!({"type":"choice_style","labeled":labeled})).unwrap();
        assert_eq!(toolbar_ui(request, &localizer).unwrap(), compact);
    }
}

#[test]
fn native_metrics_expose_the_shared_layout_roles() {
    let metrics = toolbar_ui(serde_json::from_value(serde_json::json!({"type":"metrics"})).unwrap(),
        &Localizer::shared(UiLanguage::English)).unwrap();
    assert_eq!(metrics["surface_radius"], serde_json::json!(SURFACE_RADIUS));
    assert_eq!(metrics["panel"], serde_json::json!(PANEL_CONTROL_METRICS));
    assert_eq!(metrics["layer_edge_inset"], serde_json::json!(LAYER_EDGE_INSET));
    assert_eq!(metrics["divider"], serde_json::json!({
        "size": TOOLBAR_DIVIDER_SIZE, "length": DIVIDER_LENGTH, "inset": TOOLBAR_DIVIDER_INSET,
    }));
}

#[test]
fn tool_set_queries_share_aligned_columns_and_natural_preview_geometry() {
    let localizer = Localizer::shared(UiLanguage::English);
    let columns = toolbar_ui(ToolbarUiRequest::ToolSetColumns { width: 380., natural: vec![75., 122., 84., 83., 93.], rows: false }, &localizer).unwrap();
    assert_eq!(columns, serde_json::json!([112., 151., 113.]));
    let preview = toolbar_ui(ToolbarUiRequest::ToolPreview { width: 368., caption: 26. }, &localizer).unwrap();
    assert_eq!(preview["heights"], serde_json::json!([54., 66.]));
    assert_eq!(preview["bounds"], serde_json::json!([
        {"x":0.,"y":0.,"width":368.,"height":40.},
        {"x":0.,"y":40.,"width":368.,"height":26.},
    ]));
}

#[test]
fn brush_size_tiles_fit_complete_labels_without_shrinking_the_default() {
    assert_eq!(brush_size_tile([32., 18.]), BRUSH_SIZE_TILE);
    assert_eq!(brush_size_tile([39., 20.]), [43., 46.]);
    assert_eq!(brush_size_tile([32., 50.]), [36., 76.]);
}

#[test]
fn brush_size_tile_queries_round_trip_native_label_measurements() {
    let request = serde_json::from_str(r#"{"type":"brush_size_tile","label":[39,50]}"#).unwrap();
    let result = toolbar_ui(request, &Localizer::shared(UiLanguage::English)).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&serde_json::to_string(&result).unwrap()).unwrap(), serde_json::json!([43., 76.]));
}

#[test]
fn published_tool_set_metrics_match_typed_panel_presentations() {
    let localizer = Localizer::shared(UiLanguage::English);
    let item = |action: &UiAction| ToolSetItem {
        enabled: true, disabled_reason: None, tooltip: None, label: "Select".into(), icon: "select",
        action: action.clone(), tap_action: None, selected: false, preview: None, changed: false,
    };
    for panel in [Panel::Brushes, Panel::BrushSets, Panel::SculptSets, Panel::Tools] {
        for sets_column in [false, true] {
            for actions in [vec![], vec![UiAction::Invoke { command: CommandId::TonalSelect }]] {
                let view = ToolSetView { edit: None, groups: vec![item(&UiAction::Invoke { command: CommandId::Undo })], subtools: actions.iter().map(item).collect() };
                let projected = toolbar_ui(ToolbarUiRequest::ToolSetPresentation { panel, sets_column, actions }, &localizer).unwrap();
                let typed = serde_json::to_value(view.presentation(panel, sets_column)).unwrap();
                for (key, value) in projected.as_object().unwrap() { assert_eq!(&typed[key], value, "{panel:?}/{sets_column}: {key}"); }
                assert!(projected.get("groups").is_none() && projected.get("subtools").is_none());
                let hidden = panel == Panel::Tools && sets_column;
                assert_eq!(projected["groups_visible"], !hidden, "{panel:?}/{sets_column}");
                assert_eq!(typed["groups"].as_array().unwrap().is_empty(), hidden, "{panel:?}/{sets_column}");
            }
        }
    }
}
