//! Real Wayland contacts, native paint, history and GTK Save/Open.
#[path = "../tests/parity_capture/paint_bounds.rs"]
mod paint_bounds;

use super::*;
use super::new_photo::{capture_ui, chooser, finish, invoke, ready};
use layer_core::color::{DocumentColor, RgbColor, RgbSpace, SampleDepth};
use layer_core::raster::{RasterRevision, TileKey};
use std::collections::BTreeMap;

pub(super) fn raster(w: &Workspace) -> RasterRevision {
    let gpu = w.gpu.borrow();
    let document = gpu.as_ref().unwrap().session.engine().document();
    active_raster(document).clone()
}
pub(super) fn pixels(root: &RasterRevision) -> BTreeMap<TileKey, Vec<u8>> {
    root.wait_data().unwrap().tiles.iter().map(|(key, tile)| {
        (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap())
    }).collect()
}
pub(super) fn sample(paint: &BTreeMap<TileKey, Vec<u8>>, x: u32, y: u32) -> [u8; 4] {
    let size = layer_core::raster::TILE_SIZE;
    paint.iter().find(|(key, _)| key.coordinate == [x / size, y / size]).map_or([0; 4], |(_, bytes)| {
        assert_eq!(bytes.len(), (size * size * 4) as usize);
        let offset = ((y % size * size + x % size) * 4) as usize;
        bytes[offset..offset + 4].try_into().unwrap()
    })
}

fn healthy(w: &Workspace) {
    let gpu = w.gpu.borrow();
    let session = &gpu.as_ref().unwrap().session;
    assert!(!session.rendering_suspended(), "canvas stopped: {}", w.status.text());
    assert!(session.state().host_error.is_none(), "{:?}", session.state().host_error);
    assert!(!w.status.is_visible(), "{}", w.status.text());
}
pub(super) fn committed(w: &Rc<Workspace>, before: &RasterRevision) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        pump(10); healthy(w);
        let current = raster(w);
        if current != *before && current.host_backed() { break; }
        assert!(Instant::now() < deadline, "contact did not commit pixels");
    }
    ready(w);
}

pub(super) fn stroke(input: &mut RemoteInput, w: &Workspace, from: [f32; 2], to: [f32; 2]) {
    let m = state(w).camera.document_to_surface();
    let scale = w.area.scale_factor() as f32;
    let at = |p: [f32; 2]| {
        let p = gtk::graphene::Point::new(
            (m[0] * p[0] + m[2] * p[1] + m[4]) / scale,
            (m[1] * p[0] + m[3] * p[1] + m[5]) / scale,
        );
        let p = w.area.compute_point(&w.window, &p).unwrap();
        [p.x(), p.y()]
    };
    input.perform(serde_json::json!([
        {"point": at(from), "down": true}, {"point": at(to)}, {"down": false}
    ]));
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_fill_texture_controls_and_papers() {
    let app = native_test_app("art.capycanvas.FillTexture");
    let output = std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let mut input = RemoteInput::new().timeout_secs(30);
    input.ready();
    for theme in [Theme::Light, Theme::Dark] {
        for paper in [None, Some("bristol"), Some("hot_press")] {
            let mut project = new_drawing(384, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
            if let Some(id) = paper { project.set_paper_texture(layer_core::paper::built_in_paper(id).unwrap().texture.clone()); }
            else { project = project.without_paper().unwrap(); }
            let w = Workspace::with_project(&app, Some((project, None)));
            w.window.maximize(); w.window.present(); ready(&w);
            w.dispatch(UiAction::SetTheme { theme: Some(theme) });
            let workspace = tool_settings_workspace(&w, &[CommandId::Fill, CommandId::Gradient], true, false);
            w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) });
            invoke(&w, CommandId::FitCanvas);
            w.dispatch(UiAction::SetColor { rgba: [0.85, 0.1, 0.05, 1.] });
            let empty = pixels(&raster(&w));
            for command_id in [CommandId::Fill, CommandId::LassoFill, CommandId::EncloseFill, CommandId::Gradient] {
                invoke(&w, command_id); ready(&w);
                let panel = w.panel_widget(Panel::ToolSettings);
                let strength = named::<crate::number_control::NumberControl>(&panel, "tool-setting-grain_depth");
                histogram::scroll_to(strength.upcast_ref());
                assert!(strength.is_mapped(), "{command_id:?} exposes Texture strength");
                for value in ["0", "100", "200"] {
                    edit_number(&strength, value);
                    let setting = state(&w).tool_settings.into_iter().find(|field| field.id == "grain_depth").unwrap();
                    assert_eq!(setting.value, value.parse::<f32>().unwrap() / 100.);
                }
            }
            let mut flat = None;
            for strength in ["0", "100"] {
                invoke(&w, CommandId::Fill); ready(&w);
                let control = named::<crate::number_control::NumberControl>(&w.panel_widget(Panel::ToolSettings), "tool-setting-grain_depth");
                histogram::scroll_to(control.upcast_ref()); edit_number(&control, strength);
                let before = raster(&w);
                stroke(&mut input, &w, [192., 128.], [192., 128.]);
                committed(&w, &before);
                let filled = pixels(&raster(&w));
                if strength == "0" { flat = Some(filled.clone()); }
                else {
                    if paper.is_none() { assert_eq!(Some(&filled), flat.as_ref(), "No paper remains bit-exact at 100%"); }
                    capture_ui(&w, &output, &format!("fill-texture-{}-100-{theme:?}.png", paper.unwrap_or("none")));
                }
                invoke(&w, CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)), empty);
                invoke(&w, CommandId::Redo); ready(&w); assert_eq!(pixels(&raster(&w)), filled);
                invoke(&w, CommandId::Undo); ready(&w);
            }
            w.window.destroy(); pump(100);
        }
    }
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_fill_hold_preview_with_three_reference_layers() {
    let app=native_test_app("art.capycanvas.ColdReferenceHold");
    let output=std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());std::fs::create_dir_all(&output).unwrap();
    let mut input=RemoteInput::new().timeout_secs(30);input.ready();
    let project=new_drawing(2048,512,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap().without_paper().unwrap();
    let w=Workspace::with_project(&app,Some((project,None)));w.window.maximize();w.window.present();ready(&w);
    w.dispatch(UiAction::SetTheme {theme:Some(Theme::Light)});
    let target=ui_session(&w).engine().document().working.occurrence.unwrap();
    for index in 0..3 {
        let source=layer_core::color::source::rgba8_source([2048,512],|_,y|if (252..260).contains(&y) {[16+index*32,24,40,192]}else{[0;4]});
        ui_session_mut(&w).import_layer_source("Reference",std::sync::Arc::unwrap_or_clone(source)).unwrap();w.wake();ready(&w);
        w.dispatch(UiAction::Layer {action:LayerAction::ReferenceSelection});
    }
    assert_eq!(ui_session(&w).engine().document().scene().reference_leaves().len(),3);
    w.dispatch(UiAction::Layer {action:LayerAction::Select {id:layer_ui::occurrence_token(target),mask:false}});
    let workspace=tool_settings_workspace(&w,&[CommandId::Fill],true,false);w.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)});
    invoke(&w,CommandId::FitCanvas);invoke(&w,CommandId::Fill);invoke(&w,CommandId::SelectionReference);
    invoke(&w,CommandId::EdgesLineMiddle);invoke(&w,CommandId::CloseGapsOff);
    w.dispatch(UiAction::SetToolSetting {id:"grain_depth".into(),value:0.});w.dispatch(UiAction::SetColor {rgba:[0.08,0.55,0.22,1.]});ready(&w);
    let point=[240.,240.];let m=state(&w).camera.document_to_surface();let scale=w.area.scale_factor() as f32;
    let local=gtk::graphene::Point::new((m[0]*point[0]+m[2]*point[1]+m[4])/scale,(m[1]*point[0]+m[3]*point[1]+m[5])/scale);
    let at=w.area.compute_point(&w.window,&local).unwrap();
    let displayed=|| {
        let image=w.capture_canvas(w.view_color()).unwrap();
        let camera=state(&w).camera;let m=camera.document_to_surface();
        let x=((m[0]*512.+m[2]*200.+m[4])*image.width as f32/camera.viewport[0] as f32) as usize;
        let y=((m[1]*512.+m[3]*200.+m[5])*image.height as f32/camera.viewport[1] as f32) as usize;
        <[u8;4]>::try_from(&image.bytes[y*image.stride as usize+x*4..][..4]).unwrap()
    };
    let before=raster(&w);let checkpoint=ui_session(&w).engine().checkpoint();
    assert!(paint_bounds::bounds(w.fill_gesture.upcast_ref()).is_none());
    input.perform(serde_json::json!([{"point":[at.x(),at.y()],"down":true}]));
    until(|| {pump(10);healthy(&w);state(&w).fill_gesture.is_some_and(|gesture|gesture.pill.is_some())
        && ui_session(&w).engine().backend().fill_preview_ready().is_some()},"three-reference held Fill preview");
    assert_eq!(raster(&w),before);assert_eq!(ui_session(&w).engine().checkpoint(),checkpoint);
    until(|| {pump(10);healthy(&w);let shown=displayed();
        i16::from(shown[1])-i16::from(shown[0]).max(i16::from(shown[2]))>40},"the held Fill preview is green away from the cursor");
    let overlay = paint_bounds::bounds(w.fill_gesture.upcast_ref()).expect("held fill paints a foreground overlay");
    let pill = state(&w).fill_gesture.unwrap().pill.unwrap().bounds;
    assert!(overlay.contains_point(&gtk::graphene::Point::new(pill.x+pill.width/2.,pill.y+pill.height/2.)));
    assert!(overlay.width() < w.fill_gesture.width() as f32 && overlay.height() < w.fill_gesture.height() as f32);
    capture_ui(&w,&output,"three-reference-fill-held-Light.png");
    let shown=displayed();assert!(i16::from(shown[1])-i16::from(shown[0]).max(i16::from(shown[2]))>40,"held preview is green: {shown:?}");
    let frame=ui_session(&w).engine().metrics().frames;w.wake();
    until(|| {pump(10);healthy(&w);ui_session(&w).engine().metrics().frames>frame},"the next held-preview frame");
    assert_eq!(displayed(),shown);assert_eq!(raster(&w),before);
    input.perform(serde_json::json!([{"down":false}]));committed(&w,&before);
    invoke(&w,CommandId::Undo);ready(&w);assert_eq!(raster(&w),before);
    eprintln!("PASS Light: three-reference held Fill preview, unchanged history, stable next frame, lift and Undo");
    w.window.destroy();pump(100);input.finish();
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_fill_areas_and_paint_unfilled() {
    let app=native_test_app("art.capycanvas.FillAreas");
    let output=std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());std::fs::create_dir_all(&output).unwrap();
    let mut input=RemoteInput::new().timeout_secs(30);input.ready();
    for theme in [Theme::Light,Theme::Dark] {for unfilled in [false,true] {
        let w=Workspace::with_project(&app,Some((new_drawing(384,256,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None)));
        w.window.maximize();w.window.present();ready(&w);w.dispatch(UiAction::SetTheme {theme:Some(theme)});
        let boxes=if unfilled {vec![[84,94,96,106],[144,94,156,106],[199,94,211,106]]}else{vec![[40,50,130,170],[150,50,240,170],[270,50,360,170]]};
        let source=layer_core::color::source::rgba8_source([384,256],|x,y| {
            if boxes.iter().any(|b|x>=b[0]&&x<b[2]&&y>=b[1]&&y<b[3]&&(x<b[0]+2||x>=b[2]-2||y<b[1]+2||y>=b[3]-2)) {[0,0,0,255]}else{[0;4]}
        });
        ui_session_mut(&w).import_layer_source("Area references",std::sync::Arc::unwrap_or_clone(source)).unwrap();w.wake();ready(&w);
        w.dispatch(UiAction::Layer {action:LayerAction::ReferenceSelection});
        let target=layer_core::color::source::rgba8_source([384,256],|x,y| {
            if unfilled {if boxes.iter().any(|b|x>=b[0]+2&&x<b[2]-2&&y>=b[1]+2&&y<b[3]-2) {[0;4]}else{[255;4]}}
            else if (150..240).contains(&x)&&(50..170).contains(&y) {[255;4]}
            else if (270..360).contains(&x)&&(50..170).contains(&y) {[0,0,255,255]}else{[0;4]}
        });
        ui_session_mut(&w).import_layer_source("Area target",std::sync::Arc::unwrap_or_clone(target)).unwrap();w.wake();ready(&w);
        let original=active_paint(ui_session(&w).engine().document()).clone();
        let workspace=tool_settings_workspace(&w,&[CommandId::Fill],true,false);w.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)});
        invoke(&w,CommandId::FitCanvas);invoke(&w,if unfilled {CommandId::PaintUnfilled}else{CommandId::EncloseFill});
        invoke(&w,CommandId::SelectionReference);invoke(&w,CommandId::CloseGapsOff);invoke(&w,CommandId::EdgesExact);
        w.dispatch(UiAction::SetColor {rgba:[1.,0.,0.,1.]});w.dispatch(UiAction::SetToolSetting {id:"grain_depth".into(),value:0.});ready(&w);
        let at=|p:[f32;2]| {let matrix=state(&w).camera.document_to_surface();let scale=w.area.scale_factor() as f32;
            let p=w.area.compute_point(&w.window,&gtk::graphene::Point::new((matrix[0]*p[0]+matrix[2]*p[1]+matrix[4])/scale,(matrix[1]*p[0]+matrix[3]*p[1]+matrix[5])/scale)).unwrap();[p.x(),p.y()]};
        let modes=if unfilled {vec![CommandId::FillAreasTransparent]}else{vec![CommandId::FillAreasTransparent,CommandId::FillAreasTransparentOrWhite,CommandId::FillAreasAnyColour]};
        for (mode_index,mode) in modes.into_iter().enumerate() {
            let option=named::<gtk::ToggleButton>(&w.panel_widget(Panel::ToolSettings),&format!("tool-choice-fill-areas-{mode_index}"));
            histogram::scroll_to(option.upcast_ref());input.click(screen_point(option.upcast_ref(),&w.window,[0.5,0.5]));ready(&w);
            assert!(ui_session(&w).command(mode).selected);
            if mode_index==0 {
                let source=find_named(&w.panel_widget(Panel::ToolSettings),"tool-choice-bar-selection-source").unwrap();histogram::scroll_to(&source);
                capture_ui(&w,&output,&format!("fill-areas-controls-{theme:?}-{unfilled}.png"));
            }
            let before=raster(&w);
            let original_image=w.document_pixels(10).unwrap();
            let image_pixel=|image:&layer_render::ReadbackImage,x:u32,y:u32|<[u8;4]>::try_from(&image.bytes[(y*image.stride+x*4) as usize..][..4]).unwrap();
            if unfilled {
                let control=named::<crate::number_control::NumberControl>(&w.panel_widget(Panel::ToolSettings),"tool-setting-unfilled_size");edit_number(&control,"64");
                let display_frame=||w.capture_canvas(w.view_color()).unwrap();
                let display_pixel=|image:&layer_render::ReadbackImage| {let camera=state(&w).camera;let m=camera.document_to_surface();
                    let x=((m[0]*120.+m[2]*100.+m[4])*image.width as f32/camera.viewport[0] as f32) as usize;
                    let y=((m[1]*120.+m[3]*100.+m[5])*image.height as f32/camera.viewport[1] as f32) as usize;
                    <[u8;4]>::try_from(&image.bytes[y*image.stride as usize+x*4..][..4]).unwrap()};
                let clear=display_pixel(&display_frame());assert!(clear[..3].iter().all(|value|*value>=250),"the unpainted footprint starts white: {clear:?}");
                let tinted=|image:&layer_render::ReadbackImage|display_pixel(image)[..3].iter().zip(clear).any(|(a,b)|u16::from(*a)+3<u16::from(b));
                input.perform(serde_json::json!([{"point":at([80.,100.]),"down":true},{"point":at([175.,100.])}]));
                assert_eq!(raster(&w),before,"held footprint does not edit artwork");
                let mut visible=None;
                until(|| {let image=display_frame();if tinted(&image) {visible=Some(image);true}else{false}},"the swept footprint shows an accent tint away from the cursor");
                let image=visible.unwrap();
                gtk::gdk::MemoryTexture::new(image.width as i32,image.height as i32,gtk::gdk::MemoryFormat::R8g8b8a8,&glib::Bytes::from_owned(image.bytes),image.stride as usize).save_to_png(output.join(format!("unfilled-rendered-{theme:?}.png"))).unwrap();
                let frame=ui_session(&w).engine().metrics().frames;
                until(||ui_session(&w).engine().metrics().frames>frame,"the next natural held frame");
                assert!(tinted(&display_frame()),"the held accent tint persists on the next frame");
                assert_eq!(raster(&w),before,"the tint stays presentation-only");
                capture_ui(&w,&output,&format!("unfilled-held-{theme:?}.png"));
                input.perform(serde_json::json!([{"down":false}]));
            }else{
                input.perform(serde_json::json!([{"point":at([20.,30.]),"down":true},{"point":at([375.,30.])},{"point":at([375.,190.])},{"point":at([20.,190.])},{"point":at([20.,30.])},{"down":false}]));
            }
            committed(&w,&before);let filled=pixels(&raster(&w));
            let actual_image=w.document_pixels(11).unwrap();
            let points=if unfilled {[[90,100],[150,100],[205,100]]}else{[[85,110],[195,110],[315,110]]};
            for (index,[x,y]) in points.into_iter().enumerate() {
                let changed=if unfilled {index<2}else{index<=mode_index};
                if changed {assert_eq!(image_pixel(&actual_image,x,y),[255,0,0,255],"{theme:?} {mode:?} filled {x},{y}");}
                else {assert_eq!(image_pixel(&actual_image,x,y),image_pixel(&original_image,x,y),"{theme:?} {mode:?} preserved {x},{y}");}
            }
            assert_eq!(image_pixel(&actual_image,10,10),image_pixel(&original_image,10,10));
            invoke(&w,CommandId::Undo);ready(&w);assert_eq!(active_paint(ui_session(&w).engine().document()),&original);
            invoke(&w,CommandId::Redo);ready(&w);assert_eq!(pixels(&raster(&w)),filled);
            invoke(&w,CommandId::Undo);ready(&w);
            input.perform(serde_json::json!([{"point":at([80.,100.]),"down":true},{"point":at([175.,100.])},{"key":0xff1b,"down":true},{"key":0xff1b,"down":false},{"down":false}]));
            ready(&w);assert_eq!(active_paint(ui_session(&w).engine().document()),&original,"Escape discards the footprint");
            invoke(&w,CommandId::Redo);ready(&w);assert_eq!(pixels(&raster(&w)),filled,"cancel preserves redo");invoke(&w,CommandId::Undo);ready(&w);
            eprintln!("PASS {theme:?} {mode:?} unfilled={unfilled}: target eligibility, contained/grazed areas, one Undo/Redo and cancel");
        }
        w.window.destroy();pump(100);
    }}
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_enclose_fill_pointer_workflow() {
    let app = native_test_app("art.capycanvas.EncloseFill");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("capy-enclose-{}", std::process::id())));
    std::fs::create_dir_all(&output).unwrap();
    let mut input = RemoteInput::new().timeout_secs(30);
    input.ready();
    for theme in [Theme::Light, Theme::Dark] {
        let project = new_drawing(384, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let w = Workspace::with_project(&app, Some((project, None)));
        w.window.maximize(); w.window.present(); ready(&w);
        w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        let source = layer_core::color::source::rgba8_source([384, 256], |x, y| {
            let ink = [40, 150, 270].into_iter().any(|left|
                x >= left && x < left + 90 && (50..170).contains(&y)
                    && (x < left + 6 || x >= left + 84 || !(56..164).contains(&y)));
            if ink { [0, 0, 0, 255] } else { [0; 4] }
        });
        ui_session_mut(&w).import_layer_source("Reference ink", std::sync::Arc::unwrap_or_clone(source)).unwrap();
        w.wake(); ready(&w);
        let reference = ui_session(&w).engine().document().working.occurrence.unwrap();
        let reference_pixels = pixels(&raster(&w));
        let reference_source = active_paint(ui_session(&w).engine().document()).clone();
        w.dispatch(UiAction::Layer { action: LayerAction::ReferenceSelection });
        w.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } });
        let workspace = tool_settings_workspace(&w, &[CommandId::Fill], true, false);
        w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) });
        invoke(&w, CommandId::FitCanvas);
        let fill = command(&w, CommandId::Fill);
        input.click(screen_point(fill.upcast_ref(), &w.window, [0.5, 0.5]));
        let tools = w.panel_widget(Panel::Brushes);
        assert_eq!(state(&w).tool_set.subtools.iter().map(|item| item.label.as_ref()).collect::<Vec<_>>(),
            ["Fill", "Lasso fill", "Enclose and Fill", "Paint unfilled areas"]);
        for label in ["Lasso fill", "Enclose and Fill", "Fill", "Enclose and Fill"] {
            input.click(screen_point(&mapped_label(&tools, label).unwrap(), &w.window, [0.5, 0.5]));
        }
        assert!(ui_session(&w).command(CommandId::EncloseFill).selected);
        for (index, source) in [CommandId::SelectionReference, CommandId::SelectionVisible, CommandId::SelectionEditing, CommandId::SelectionReference].into_iter().enumerate() {
            let panel = w.panel_widget(Panel::ToolSettings);
            let option = named::<gtk::ToggleButton>(&panel, &format!("tool-choice-selection-source-{}", index % 3));
            histogram::scroll_to(option.upcast_ref());
            input.click(screen_point(option.upcast_ref(), &w.window, [0.5, 0.5]));
            assert!(option.is_active());
            assert_eq!(state(&w).tool_extra.iter().find_map(|option| match option { layer_ui::ToolOption::Choice { id: "selection-source", items, .. } => Some(items.iter().map(|item| item.label.as_ref()).collect::<Vec<_>>()), _ => None }).unwrap(),
                ["Reference layers", "All visible layers", "This layer"]);
            assert!(ui_session(&w).command(source).selected);
            assert!(ui_session(&w).command(CommandId::EncloseFill).selected,
                "source choices preserve the Enclose variant");
        }
        let checklist = state(&w).tool_extra.into_iter().find_map(|option| match option {
            layer_ui::ToolOption::Checklist { id: "reference-layers", items, .. } => Some(items), _ => None,
        }).unwrap();
        assert!(!checklist.iter().any(|item| item.label.as_ref() == "Paper"));
        let reference_index = checklist.iter().position(|item| item.label.as_ref() == "Reference ink").unwrap();
        let check = named::<gtk::CheckButton>(&w.panel_widget(Panel::ToolSettings), &format!("tool-check-reference-layers-{reference_index}"));
        histogram::scroll_to(check.upcast_ref());
        assert!(check.is_active());
        input.click(screen_point(check.upcast_ref(), &w.window, [0.5, 0.5])); ready(&w);
        assert!(!ui_session(&w).engine().document().scene().occurrence(reference).unwrap().reference);
        invoke(&w, CommandId::Undo); ready(&w);
        assert!(ui_session(&w).engine().document().scene().occurrence(reference).unwrap().reference);
        invoke(&w, CommandId::Redo); ready(&w);
        assert!(!ui_session(&w).engine().document().scene().occurrence(reference).unwrap().reference);
        invoke(&w, CommandId::Undo); ready(&w);
        assert!(find_named(&w.panel_widget(Panel::ToolSettings), "tool-action-StopAtColors").is_none());
        assert!(ui_session(&w).command(CommandId::FillAreasTransparent).selected);
        capture_ui(&w, &output, &format!("enclose-controls-{theme:?}.png"));
        let source = find_named(&w.panel_widget(Panel::ToolSettings), "tool-choice-bar-selection-source").unwrap();
        histogram::scroll_to(&source);
        capture_ui(&w, &output, &format!("enclose-source-{theme:?}.png"));
        for (id, value) in [("grain_depth", "0"), ("tolerance", "15")] {
            let control = named::<crate::number_control::NumberControl>(
                &w.panel_widget(Panel::ToolSettings), &format!("tool-setting-{id}"));
            assert!(control.is_mapped(), "{id} is visible for Enclose and Fill");
            edit_number(&control, value);
        }
        for (id, index) in [("close-gaps", 1), ("region-edges", 2), ("region-edges", 1)] {
            let option = named::<gtk::ToggleButton>(&w.panel_widget(Panel::ToolSettings), &format!("tool-choice-{id}-{index}"));
            histogram::scroll_to(option.upcast_ref());
            input.click(screen_point(option.upcast_ref(), &w.window, [0.5, 0.5]));
            assert!(option.is_active());
            assert_eq!(state(&w).tool_settings.iter().any(|field| field.id == "edge_offset"), id == "region-edges" && index == 2);
        }
        let smooth = named::<gtk::CheckButton>(&w.panel_widget(Panel::ToolSettings), "tool-action-SmoothRegionEdges");
        histogram::scroll_to(smooth.upcast_ref());
        input.click(screen_point(smooth.upcast_ref(), &w.window, [0.5, 0.5]));
        assert!(!ui_session(&w).command(CommandId::SmoothRegionEdges).selected);
        w.dispatch(UiAction::SetColor { rgba: [0.85, 0.1, 0.05, 1.] });
        ready(&w);
        let empty = pixels(&raster(&w));
        let camera = state(&w).camera;
        let scale = w.area.scale_factor() as f32;
        let matrix = camera.document_to_surface();
        let logical = |p: [f32; 2]| [
            (matrix[0] * p[0] + matrix[2] * p[1] + matrix[4]) / scale,
            (matrix[1] * p[0] + matrix[3] * p[1] + matrix[5]) / scale,
        ];
        let canvas_at = |p: [f32; 2]| {
            let p = w.area.compute_point(&w.window, &gtk::graphene::Point::new(p[0], p[1])).unwrap();
            [p.x(), p.y()]
        };
        let at = |p| canvas_at(logical(p));
        let before = raster(&w);
        input.perform(serde_json::json!([
            {"point":at([20.,30.]),"down":true}, {"point":at([315.,30.])},
            {"point":at([315.,190.])}, {"point":at([20.,190.])},
            {"point":at([20.,30.])}, {"down":false}
        ]));
        committed(&w, &before);
        let filled = pixels(&raster(&w));
        for [x, y] in [[85, 110], [195, 110]] {
            let rgba = sample(&filled, x, y);
            assert!(rgba[0] > 180 && rgba[1] < 80 && rgba[3] == 255, "enclosed hole {x},{y}: {rgba:?}");
        }
        for [x, y] in [[25, 110], [42, 110], [140, 110], [290, 110], [85, 195]] {
            assert_eq!(sample(&filled, x, y)[3], 0, "only enclosed transparent holes reach the paint destination at {x},{y}");
        }
        let reference_now = || {
            let gpu = w.gpu.borrow();
            let document = gpu.as_ref().unwrap().session.engine().document();
            let source = document.scene().paint_source(reference).unwrap();
            assert_eq!(source, &reference_source, "reference originals and operations stay exact");
            pixels(&source.raster)
        };
        assert_eq!(reference_now(), reference_pixels);
        capture_ui(&w, &output, &format!("enclose-{theme:?}.png"));
        invoke(&w, CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)), empty);
        invoke(&w, CommandId::Redo); ready(&w); assert_eq!(pixels(&raster(&w)), filled);
        invoke(&w, CommandId::Undo); ready(&w);
        input.perform(serde_json::json!([
            {"point":at([20.,30.]),"down":true}, {"point":at([315.,30.])},
            {"point":at([315.,190.])}, {"point":at([20.,190.])},
            {"key":0xff1b,"down":true}, {"key":0xff1b,"down":false}, {"down":false}
        ]));
        ready(&w);
        assert_eq!(pixels(&raster(&w)), empty, "Escape cancels an active enclosure");
        invoke(&w, CommandId::Redo); ready(&w);
        assert_eq!(pixels(&raster(&w)), filled, "cancel preserves the redo entry");
        assert_eq!(reference_now(), reference_pixels);
        invoke(&w, CommandId::Undo); ready(&w);
        input.click(screen_point(&mapped_label(&tools, "Fill").unwrap(), &w.window, [0.5, 0.5]));
        let lines = named::<gtk::ToggleButton>(&w.panel_widget(Panel::ToolSettings), "tool-choice-selection-source-0");
        histogram::scroll_to(lines.upcast_ref());
        input.click(screen_point(lines.upcast_ref(), &w.window, [0.5, 0.5]));
        let stop = named::<gtk::CheckButton>(&w.panel_widget(Panel::ToolSettings), "tool-action-StopAtColors");
        histogram::scroll_to(stop.upcast_ref());
        assert!(stop.is_active() && ui_session(&w).command(CommandId::StopAtColors).selected);
        for selected in [false, true] {
            input.click(screen_point(stop.upcast_ref(), &w.window, [0.5, 0.5]));
            assert_eq!(ui_session(&w).command(CommandId::StopAtColors).selected, selected);
        }
        for (index, everywhere) in [(0, false), (1, true)] {
            let scope = named::<gtk::DropDown>(&w.panel_widget(Panel::ToolSettings), "tool-action-group-fill-scope");
            histogram::scroll_to(scope.upcast_ref());
            input.click(screen_point(scope.upcast_ref(), &w.window, [0.5, 0.5]));
            input.key(0xff50);
            for _ in 0..index { input.key(0xff54); }
            input.key(0xff0d);
            let before = raster(&w);
            stroke(&mut input, &w, [85., 110.], [85., 110.]);
            committed(&w, &before);
            let result = pixels(&raster(&w));
            assert_eq!(sample(&result, 85, 110)[3], 255);
            for [x, y] in [[195, 110], [290, 110], [25, 110]] {
                assert_eq!(sample(&result, x, y)[3], if everywhere { 255 } else { 0 });
            }
            invoke(&w, CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)), empty);
            invoke(&w, CommandId::Redo); ready(&w); assert_eq!(pixels(&raster(&w)), result);
            invoke(&w, CommandId::Undo); ready(&w);
        }
        let target = layer_ui::occurrence_token(ui_session(&w).engine().document().working.occurrence.unwrap());
        w.dispatch(UiAction::Layer { action: LayerAction::Select { id: layer_ui::occurrence_token(reference), mask: false } });
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Eraser as u32 });
        w.dispatch(UiAction::SetBrushSize { value: 8. }); ready(&w);
        let before = raster(&w);
        stroke(&mut input,&w,[84.,45.],[84.,62.]); committed(&w,&before);
        let gapped_reference = raster(&w);
        assert_ne!(gapped_reference,before);
        w.dispatch(UiAction::Layer { action: LayerAction::Select { id: target, mask: false } });
        invoke(&w,CommandId::Fill);
        invoke(&w, CommandId::FillConnected);
        invoke(&w, CommandId::CloseGapsAuto);
        let before = raster(&w);
        input.perform(serde_json::json!([{ "point":at([85.,110.]), "down":true }]));
        let deadline = Instant::now() + Duration::from_secs(15);
        let held = loop {
            pump(10); healthy(&w);
            if let Some(view) = state(&w).fill_gesture.filter(|view| view.pill.is_some()) { break view; }
            assert!(Instant::now() < deadline, "Fill hold did not publish its controls");
        };
        let pill = held.pill.as_ref().unwrap();
        assert_eq!(pill.label.as_ref(), "Close gaps");
        assert!(held.resize_cursor);
        assert_eq!(raster(&w), before);
        let suffix = if theme == Theme::Light { "light" } else { "dark" };
        input.perform(serde_json::json!([{ "capture":format!("fill-held-{suffix}") }]));
        input.perform(serde_json::json!([{ "point":canvas_at([pill.track[1],held.tip[1]]) }]));
        assert_eq!(state(&w).fill_gesture.unwrap().pill.unwrap().value.as_ref(), "64 px");
        input.perform(serde_json::json!([{ "down":false }]));
        committed(&w,&before);
        let first = pixels(&raster(&w));
        assert_eq!(sample(&first,85,110)[3],255);
        assert_eq!(sample(&first,195,110)[3],0);
        let seals = state(&w).fill_gesture.unwrap().seals;
        assert!(!seals.is_empty());
        let neighbour = logical([195.,110.]);
        for [a,b] in seals.iter() {
            assert!((0..2).any(|axis| neighbour[axis] < a[axis].min(b[axis])-6.
                || neighbour[axis] > a[axis].max(b[axis])+6.), "neighbour stays outside every seal hit radius");
        }
        let before = raster(&w);
        input.click(at([195.,110.])); committed(&w,&before);
        assert_eq!(sample(&pixels(&raster(&w)),195,110)[3],255);
        invoke(&w,CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)),first);
        invoke(&w,CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)),empty);
        invoke(&w,CommandId::SelectionEditing);
        let before = raster(&w);
        input.perform(serde_json::json!([{ "point":at([85.,110.]), "down":true }]));
        let deadline = Instant::now() + Duration::from_secs(15);
        let held = loop {
            pump(10); healthy(&w);
            if let Some(view) = state(&w).fill_gesture.filter(|view| view.pill.is_some()) { break view; }
            assert!(Instant::now() < deadline, "Tolerance hold did not publish its controls");
        };
        let pill = held.pill.as_ref().unwrap();
        assert_eq!(pill.label.as_ref(),"Tolerance");
        assert_eq!(raster(&w),before);
        input.perform(serde_json::json!([{ "point":canvas_at([pill.track[1],held.tip[1]]) }]));
        assert_eq!(state(&w).fill_gesture.unwrap().pill.unwrap().value.as_ref(),"100 %");
        input.perform(serde_json::json!([{ "down":false }])); committed(&w,&before);
        invoke(&w,CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)),empty);
        invoke(&w,CommandId::SelectionReference);
        invoke(&w,CommandId::CloseGapsAuto);
        edit_number(&named::<crate::number_control::NumberControl>(
            &w.panel_widget(Panel::ToolSettings),"tool-setting-tolerance"),"15");
        let before = raster(&w);
        input.perform(serde_json::json!([
            { "point":at([85.,110.]),"down":true },
            { "point":at([195.,110.]) }, { "down":false }
        ])); committed(&w,&before);
        let dragged = pixels(&raster(&w));
        assert_eq!(sample(&dragged,85,110)[3],255);
        assert_eq!(sample(&dragged,195,110)[3],255);
        assert_eq!(ui_session(&w).engine().document().scene().paint_source(reference).unwrap().raster,gapped_reference);
        invoke(&w,CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)),empty);
        invoke(&w,CommandId::Undo); ready(&w); assert_eq!(reference_now(),reference_pixels);
        w.dispatch(UiAction::Layer { action: LayerAction::Select { id: target, mask: false } });
        w.dispatch(UiAction::Invoke { command: CommandId::FillConnected });
        for (from,to,seed,other) in [([85.,50.],[85.,170.],[65.,110.],[105,110]),([40.,110.],[130.,110.],[85.,85.],[85,135])] {
            w.dispatch(UiAction::Layer { action: LayerAction::Select { id: layer_ui::occurrence_token(reference), mask: false } });
            w.dispatch(UiAction::SelectBrush { id: 2 });w.dispatch(UiAction::SetBrushSize { value: 8. });
            w.dispatch(UiAction::SetColor { rgba: [0.,0.,0.,1.] });ready(&w);
            let before = raster(&w);
            stroke(&mut input,&w,from,to);committed(&w,&before);
            let edited_reference = raster(&w);
            w.dispatch(UiAction::SetColor { rgba: [0.85,0.1,0.05,1.] });
            w.dispatch(UiAction::Layer { action: LayerAction::Select { id: target, mask: false } });
            let before_fill = raster(&w);
            w.dispatch(UiAction::Invoke { command: CommandId::Fill });
            input.perform(serde_json::json!([{"point":at(seed),"down":true},{"down":false}]));
            committed(&w,&before_fill);
            let result = pixels(&raster(&w));
            assert_eq!(sample(&result,seed[0] as u32,seed[1] as u32)[3],255);
            assert_eq!(sample(&result,other[0],other[1])[3],0,"Fill uses the edited reference divider");
            assert_eq!(ui_session(&w).engine().document().scene().paint_source(reference).unwrap().raster,edited_reference);
            invoke(&w,CommandId::Undo);ready(&w);assert_eq!(pixels(&raster(&w)),empty);
            invoke(&w,CommandId::Undo);ready(&w);assert_eq!(reference_now(),reference_pixels);
            w.dispatch(UiAction::Layer { action: LayerAction::Select { id: target, mask: false } });
        }
        eprintln!("PASS {theme:?}: edited cached reference, immediate Fill, exact fill/edit Undo");
        let mut layout = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
        for zone in &mut layout.header.zones {
            zone.retain(|entry| matches!(entry.item, HeaderItem::Capy | HeaderItem::Tool {
                control: ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill }
            }));
        }
        w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
            layout, ..WorkspaceState::default()
        }) });
        invoke(&w, CommandId::EncloseFill); invoke(&w, CommandId::Hand); ready(&w);
        let id = state(&w).workspace.layout.header.entries().find(|entry| entry.item == HeaderItem::Tool {
            control: ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill }
        }).unwrap().id;
        let header = find_named(w.window.upcast_ref(), &format!("header-item-{id}")).unwrap();
        let at = screen_point(&header, &w.window, [0.5, 0.5]);
        input.click(at); ready(&w);
        assert!(ui_session(&w).command(CommandId::EncloseFill).selected);
        input.click(at); ready(&w);
        assert_eq!(state(&w).customization.drawer.as_ref().unwrap().columns, [vec![Panel::Tools], vec![Panel::ToolSettings]]);
        let tools = find_named(w.window.upcast_ref(), "drawer-panel-Tools").unwrap();
        for label in ["Fill", "Lasso fill", "Enclose and Fill"] { assert!(mapped_label(&tools, label).is_some()); }
        capture_ui(&w, &output, &format!("sketch-fill-{theme:?}.png"));
        input.click(at); ready(&w);
        let destination = screen_point(w.area.upcast_ref(), &w.window, [0.5, 0.5]);
        input.perform(serde_json::json!([
            {"point": at, "down": true}, {"point": destination}, {"down": false}
        ]));
        ready(&w);
        assert_eq!(state(&w).workspace.layout.bubbles.bubbles.len(), 1);
        healthy(&w);
        eprintln!("PASS {theme:?}: reference holes, separate paint source, untouched exterior/ink/reference, one undo/redo and native Escape");
        w.window.destroy(); pump(100);
    }
    input.finish();
}

#[test]
#[ignore = "isolated Mutter native-input.js --native-test=native_portable_paint_pointer_workflow"]
#[allow(deprecated)]
fn native_portable_paint_pointer_workflow() {
    let app = native_test_app("art.capycanvas.EditingTools");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("capy-editing-{}", std::process::id())));
    std::fs::create_dir_all(&output).unwrap();
    let mut input = RemoteInput::new().timeout_secs(20);
    input.ready();
    for (space, depth) in [
        (RgbSpace::Srgb, SampleDepth::U8),
        (RgbSpace::Srgb, SampleDepth::U16),
        (RgbSpace::DisplayP3, SampleDepth::F16),
    ] {
        let mut project = new_drawing(384, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        composition_mut(&mut project).color = DocumentColor { space, depth };
        composition_mut(&mut project).blend = project.composition().blend.for_depth(depth);
        let w = Workspace::with_project(&app, Some((project, None)));
        w.window.maximize(); w.window.present(); ready(&w);
        invoke(&w, CommandId::FitCanvas);
        let foreground = if depth.is_float() {
            RgbColor::from_linear(RgbSpace::DisplayP3, [8., -0.125, 2., 0.625]).unwrap()
        } else { RgbColor::new(RgbSpace::DisplayP3, [1., 0., 0., 0.625]).unwrap() };
        w.dispatch(UiAction::Color { action: layer_ui::ColorAction::Definition { color: foreground } });
        w.dispatch(UiAction::SetBrushOpacity { value: 1. });
        let empty = pixels(&raster(&w));
        // The old bucket validation error arrived from frame() and stopped the
        // renderer. Real GTK contacts must complete asynchronous publication.
        invoke(&w, CommandId::Fill);
        let before = raster(&w);
        stroke(&mut input, &w, [96., 128.], [96., 128.]); committed(&w, &before);
        let filled = pixels(&raster(&w)); assert_ne!(filled, empty);
        assert!(filled.keys().any(|k| k.coordinate[0] == 1), "fill crosses page boundary");
        capture_ui(&w, &output, &format!("{depth:?}-bucket.png"));
        invoke(&w, CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)), empty);
        invoke(&w, CommandId::Redo); ready(&w); assert_eq!(pixels(&raster(&w)), filled); healthy(&w);
        // Each gradient contact must change stored pixels and be one exactly
        // reversible history edit, including transparent and radial modes.
        for (radial, transparent) in [(false, false), (false, true), (true, false), (true, true)] {
            invoke(&w, CommandId::Gradient);
            w.dispatch(UiAction::Layer { action: LayerAction::Tool {
                tool: LayerCanvasTool::Gradient { shape:if radial {layer_core::GradientShape::Radial} else {layer_core::GradientShape::Linear} },
            } });
            let mut color=state(&w).colors.background;color.rgba[3]=if transparent {0.} else {1.};
            w.dispatch(UiAction::Effect {action:layer_ui::EffectAction::Gradient {target:layer_ui::GradientDestination::Tool {epoch:state(&w).document_file.epoch},edit:layer_ui::GradientEdit::Stop {index:Some(1),position:1.,color:Some(color),remove:false}}});
            let before = raster(&w); let old = pixels(&before);
            stroke(&mut input, &w, [64., 64.], [320., 192.]); committed(&w, &before);
            let edited = pixels(&raster(&w)); assert_ne!(edited, old);
            invoke(&w, CommandId::Undo); ready(&w); assert_eq!(pixels(&raster(&w)), old);
            invoke(&w, CommandId::Redo); ready(&w); assert_eq!(pixels(&raster(&w)), edited); healthy(&w);
        }
        invoke(&w, CommandId::Figure);
        w.dispatch(UiAction::Layer { action: LayerAction::Tool {
            tool: LayerCanvasTool::Figure { shape: layer_core::FigureShape::Rectangle, paint: layer_core::FigurePaint::Both },
        } });
        let before = raster(&w);
        stroke(&mut input, &w, [100., 80.], [280., 180.]); committed(&w, &before);
        let edited = pixels(&raster(&w));
        capture_ui(&w, &output, &format!("{depth:?}-edited.png"));
        // Actual GTK Save/Open worker and chooser; compare every native sample.
        let name = format!("portable-paint-{depth:?}-{}.capy", std::process::id());
        let path = output.join(&name);
        invoke(&w, CommandId::SaveDocument);
        let save = chooser();
        save.set_current_folder(Some(&gtk::gio::File::for_path(&output))).unwrap();
        save.set_current_name(&name); pump(150); save.response(gtk::ResponseType::Accept); finish(&w);
        assert!(!state(&w).document_file.modified);
        let opened = Rc::new(RefCell::new(None)); let result = opened.clone();
        *w.open_document.borrow_mut() = Some(Rc::new(move |project, location| {
            *result.borrow_mut() = Some((project, location));
        }));
        invoke(&w, CommandId::OpenDocument);
        let open = chooser(); open.set_file(&gtk::gio::File::for_path(&path)).unwrap();
        pump(150); open.response(gtk::ResponseType::Accept); finish(&w);
        let (project, location) = opened.borrow_mut().take().expect("Open published a document");
        assert_eq!(project.composition().color, DocumentColor { space, depth });
        assert_eq!(pixels(&paint_at(&project, 0).raster), edited);
        w.window.destroy(); pump(100);
        let restored = Workspace::with_project(&app, Some((project, location)));
        restored.window.maximize(); restored.window.present(); ready(&restored);
        invoke(&restored, CommandId::FitCanvas);
        assert_eq!(pixels(&raster(&restored)), edited);
        invoke(&restored, CommandId::Fill);
        restored.dispatch(UiAction::Color { action: layer_ui::ColorAction::Definition { color: foreground } });
        let before = raster(&restored);
        stroke(&mut input, &restored, [190., 120.], [190., 120.]); committed(&restored, &before);
        assert_ne!(pixels(&raster(&restored)), edited, "continue painting after reopening");
        invoke(&restored, CommandId::Undo); ready(&restored);
        assert_eq!(pixels(&raster(&restored)), edited); healthy(&restored);
        eprintln!("PASS {space:?}/{depth:?}: bucket, four gradients, rectangle, exact undo/redo, GTK Save/Open, continue painting");
        restored.window.destroy(); pump(100);
    }
    input.finish();
}


#[derive(serde::Deserialize)]
struct FillEdgeSheet { size:[u32;2], alpha:FillAlphaPlate, solid:FillSolidPlate }
#[derive(serde::Deserialize)]
struct FillAlphaPlate { r#box:[u32;4], width:u32, line:[u8;4], fill:[u8;4], seed:[u32;2] }
#[derive(serde::Deserialize)]
struct FillSolidPlate { edge_x:u32, ramp:[u32;2], seed:[u32;2], source:[u8;4], neighbor:[u8;4], fill:[u8;4] }
fn fringe_error_summary(errors:&mut [u8])->serde_json::Value {
    errors.sort_unstable();let count=errors.len();
    serde_json::json!({"samples":count,"max":errors.last().copied().unwrap_or(0),
        "p95":if count==0 {0}else{errors[(count*95).div_ceil(100)-1]}})
}
fn fill_edge_plates(app:&adw::Application,input:&mut RemoteInput,theme:Theme,output:&std::path::Path) {
    let sheet:FillEdgeSheet=serde_json::from_str(include_str!("../../../tools/fixtures/fill-edges.json")).unwrap();
    assert!(sheet.solid.ramp[0]<sheet.solid.edge_x&&sheet.solid.edge_x<sheet.solid.ramp[1]);
    let decode=|color:[u8;4]|color.map(|code|layer_core::color::srgb_decode(f32::from(code)/255.));
    let encode=|color:[f32;4]|std::array::from_fn(|channel| {
        let value=if channel==3 {color[channel]}else{layer_core::color::srgb_encode(color[channel])};
        (value.clamp(0.,1.)*255.).round() as u8
    });
    for solid in [false,true] {
        let name=if solid {"solid"}else{"alpha-above"};
        let fill=if solid {sheet.solid.fill}else{sheet.alpha.fill};
        let seed=if solid {sheet.solid.seed}else{sheet.alpha.seed};
        let grid=(0..sheet.size[0]*sheet.size[1]).map(|index| {
            let [x,y]=[index%sheet.size[0],index/sheet.size[0]];
            if solid {
                let fraction=((sheet.solid.ramp[1] as f32-x as f32-0.5)/(sheet.solid.ramp[1]-sheet.solid.ramp[0]) as f32).clamp(0.,1.);
                let source=decode(sheet.solid.source);let neighbor=decode(sheet.solid.neighbor);let replacement=decode(fill);
                let mix=|color:[f32;4]|encode(std::array::from_fn(|channel|if channel==3 {1.}else{fraction*color[channel]+(1.-fraction)*neighbor[channel]}));
                (mix(source),mix(replacement),fraction==1.,fraction==0.)
            }else{
                let [left,top,right,bottom]=sheet.alpha.r#box.map(|v|v as f32);
                let [px,py]=[x as f32+0.5,y as f32+0.5];
                let inside=px>left&&px<right&&py>top&&py<bottom;
                let distance=if inside {(px-left).min(right-px).min(py-top).min(bottom-py)}
                    else{(left-px).max(px-right).max(0.).hypot((top-py).max(py-bottom).max(0.))};
                let coverage=(sheet.alpha.width as f32*0.5+0.5-distance).clamp(0.,1.);
                let mut original=sheet.alpha.line;original[3]=(f32::from(original[3])*coverage).round() as u8;
                let alpha=f32::from(original[3])/255.;let remaining=if inside {1.-alpha}else{0.};
                let combined=remaining+alpha*(1.-remaining);
                let line=original.map(|code|f32::from(code)/255.);let replacement=fill.map(|code|f32::from(code)/255.);
                let expected=if combined==0. {[0;4]}else{std::array::from_fn(|channel| {
                    let value=if channel==3 {combined}else{(replacement[channel]*remaining+line[channel]*alpha*(1.-remaining))/combined};
                    (value.clamp(0.,1.)*255.).round() as u8
                })};
                (original,expected,inside&&alpha==0.,!inside)
            }
        }).collect::<Vec<_>>();
        assert!(grid.iter().any(|(pixel,_,_,_)|if solid {*pixel!=sheet.solid.source&&*pixel!=sheet.solid.neighbor}else{pixel[3]>0&&pixel[3]<255}));
        let w=Workspace::with_project(app,Some((new_drawing(sheet.size[0],sheet.size[1],&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None)));
        w.window.maximize();w.window.present();ready(&w);w.dispatch(UiAction::SetTheme {theme:Some(theme)});
        assert_eq!(ui_session(&w).engine().document().composition().blend,layer_core::BlendSpace::Perceptual);
        let source=layer_core::color::source::rgba8_source(sheet.size,|x,y|grid[(y*sheet.size[0]+x) as usize].0);
        ui_session_mut(&w).import_layer_source("Edge source",std::sync::Arc::unwrap_or_clone(source)).unwrap();w.wake();ready(&w);
        let reference=ui_session(&w).engine().document().working.occurrence.unwrap();let original_source=active_paint(ui_session(&w).engine().document()).clone();
        if !solid {w.dispatch(UiAction::Layer {action:LayerAction::ReferenceSelection});w.dispatch(UiAction::Layer {action:LayerAction::New {group:false,clipped:false}});}
        let workspace=tool_settings_workspace(&w,&[CommandId::Fill],true,false);w.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)});
        invoke(&w,CommandId::FitCanvas);invoke(&w,CommandId::Fill);
        invoke(&w,if solid {CommandId::SelectionEditing}else{CommandId::SelectionReference});
        invoke(&w,CommandId::CloseGapsOff);invoke(&w,CommandId::EdgesLineMiddle);
        if ui_session(&w).command(CommandId::SmoothRegionEdges).selected {invoke(&w,CommandId::SmoothRegionEdges);}
        w.dispatch(UiAction::SetToolSetting {id:"grain_depth".into(),value:0.});w.dispatch(UiAction::SetToolSetting {id:"tolerance".into(),value:0.05});
        w.dispatch(UiAction::SetBrushOpacity {value:1.});w.dispatch(UiAction::SetColor {rgba:fill.map(|v|f32::from(v)/255.)});ready(&w);
        let before=raster(&w);let before_pixels=pixels(&before);
        scribble_path(input,&w,&[seed.map(|v|v as f32),seed.map(|v|v as f32)]);committed(&w,&before);invoke(&w,CommandId::FitCanvas);ready(&w);
        let filled=pixels(&raster(&w));
        for (index,(_,_,interior,other)) in grid.iter().enumerate() {
            let [x,y]=[index as u32%sheet.size[0],index as u32/sheet.size[0]];let actual=sample(&filled,x,y);
            if *interior {assert_eq!(actual,fill,"{name} exact interior {x},{y}");}
            if solid&&!*other {assert_eq!(actual[0],0,"solid retained old red at {x},{y}: {actual:?}");}
            if *other {let original=if solid {grid[index].0}else{sample(&before_pixels,x,y)};
                assert!(actual.iter().zip(original).all(|(a,b)|a.abs_diff(b)<=1),"{name} changed other face {x},{y}: {actual:?} != {original:?}");}
        }
        if !solid {assert_eq!(ui_session(&w).engine().document().scene().paint_source(reference).unwrap(),&original_source);}
        input.perform(serde_json::json!([{"pen":"move","point":screen_point(command(&w,CommandId::Fill).upcast_ref(),&w.window,[0.5,0.5])}]));
        capture_ui(&w,output,&format!("edge-{name}-{theme:?}.png"));
        let actual=w.document_pixels(1).unwrap();
        assert_eq!([actual.width,actual.height],sheet.size);
        let direct=Workspace::with_project(app,Some((new_drawing(sheet.size[0],sheet.size[1],&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None)));
        direct.window.maximize();direct.window.present();ready(&direct);direct.dispatch(UiAction::SetTheme {theme:Some(theme)});
        let source=layer_core::color::source::rgba8_source(sheet.size,|x,y|grid[(y*sheet.size[0]+x) as usize].1);
        ui_session_mut(&direct).import_layer_source("Direct F",std::sync::Arc::unwrap_or_clone(source)).unwrap();direct.wake();ready(&direct);
        let workspace=tool_settings_workspace(&direct,&[CommandId::Fill],true,false);direct.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)});invoke(&direct,CommandId::FitCanvas);ready(&direct);
        invoke(&direct,CommandId::Fill);
        let expected=direct.document_pixels(2).unwrap();
        assert_eq!([expected.width,expected.height],sheet.size);
        let mut corner_errors=Vec::new();
        for (index,(_,_,_,other)) in grid.iter().enumerate() {
            let [x,y]=[index as u32%sheet.size[0],index as u32/sheet.size[0]];let point=[x as f32+0.5,y as f32+0.5];
            let read=|image:&layer_render::ReadbackImage|<[u8;4]>::try_from(&image.bytes[(y*image.stride+x*4) as usize..][..4]).unwrap();
            let a=read(&actual);let b=read(&expected);let error=a.iter().zip(b).map(|(a,b)|a.abs_diff(b)).max().unwrap();
            let [left,top,right,bottom]=sheet.alpha.r#box.map(|v|v as f32);let radius=sheet.alpha.width as f32*0.5+0.5;
            let corner=!solid&&(point[0]-left).abs().min((point[0]-right).abs())<radius
                &&(point[1]-top).abs().min((point[1]-bottom).abs())<radius;
            if corner {corner_errors.push(error);}
            if !corner||*other {let bound=if *other {1}else{3};
                assert!(error<=bound,"{name} direct F {x},{y}: {a:?} != {b:?} ({bound} codes)");
            }
        }
        let summary=fringe_error_summary(&mut corner_errors);
        std::fs::write(output.join(format!("edge-{name}-profiles-{theme:?}.json")),serde_json::to_vec_pretty(&summary).unwrap()).unwrap();
        eprintln!("PROFILE {theme:?} {name} overlapping corners: {summary}");
        direct.window.destroy();pump(100);invoke(&w,CommandId::Undo);ready(&w);assert_eq!(pixels(&raster(&w)),before_pixels,"{name} exact Undo");
        if solid {assert_eq!(active_paint(ui_session(&w).engine().document()),&original_source);}
        healthy(&w);w.window.destroy();pump(100);eprintln!("PASS {theme:?} {name}: direct F, exact interior, unchanged far side and Undo");
    }
}

#[derive(serde::Deserialize)]
struct ScribbleSheet { size: [u32; 2], cases: Vec<ScribbleCase> }
#[derive(serde::Deserialize)]
struct ScribbleCase {
    name: String, preset: u32, vector: bool, paper: String, bounds: [u32; 4], angle: u32, gap: u32,
    direction: String, size: f32, paths: Vec<Vec<[f32; 2]>>, junctions: Vec<[f32; 2]>, regions: Vec<ScribbleRegion>, eraser: Vec<[f32; 2]>,
}
#[derive(serde::Deserialize)]
struct ScribbleRegion {
    side: String, seed: [f32; 2], polygon: Vec<[f32; 2]>, centres: Vec<[f32; 2]>, empty_probes: Vec<[f32; 2]>, wash_samples: Vec<[u32; 2]>, known_empty_centres: Vec<[f32; 2]>,
    #[serde(default)] known_misses: BTreeMap<String,usize>,
    #[serde(default)] known_leaks: BTreeMap<String,usize>,
    #[serde(default)] known_filled_probes: BTreeMap<String,Vec<usize>>,
}
fn geometry_distance(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let t = (((point[0] - a[0]) * d[0] + (point[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(f32::EPSILON)).clamp(0., 1.);
    ((point[0] - a[0] - d[0] * t).powi(2) + (point[1] - a[1] - d[1] * t).powi(2)).sqrt()
}
fn geometry_inside(point: [f32; 2], polygon: &[[f32; 2]]) -> bool {
    let mut inside = false;
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (a[1] > point[1]) != (b[1] > point[1]) && point[0] < (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1]) + a[0] { inside = !inside; }
    }
    inside
}
fn scribble_distance(case: &ScribbleCase, region: &ScribbleRegion, point: [f32; 2]) -> f32 {
    let edge = region.polygon.iter().zip(region.polygon.iter().cycle().skip(1)).map(|(a, b)| geometry_distance(point, *a, *b));
    edge.chain(case.paths.iter().flat_map(|path| path.windows(2)).map(|p| geometry_distance(point, p[0], p[1]))).fold(f32::INFINITY, f32::min)
}
fn score_scribble(case: &ScribbleCase, region: &ScribbleRegion, paint: &BTreeMap<TileKey, Vec<u8>>, reference: &layer_render::ReadbackImage, outside_cell: usize) -> (usize,serde_json::Value) {
    let band = case.size * 0.5 + 1.5;
    let source_pixel=|x:u32,y:u32|<[u8;4]>::try_from(&reference.bytes[(y*reference.stride+x*4) as usize..][..4]).unwrap();
    let coverage=|x,y| {
        let source=source_pixel(x,y)[3];let alpha=sample(paint,x,y)[3];
        if source==255 {assert_eq!(alpha,0,"{} painted over opaque reference at {x},{y}",case.name);255}
        else{(f32::from(alpha)*255./f32::from(255-source)).round().min(255.) as u8}
    };
    let mut missed = 0;let mut leaked = outside_cell;
    for y in case.bounds[1]..case.bounds[1] + case.bounds[3] {
        for x in case.bounds[0]..case.bounds[0] + case.bounds[2] {
            let point = [x as f32 + 0.5, y as f32 + 0.5];
            let line = scribble_distance(case, region, point);
            let alpha = sample(paint, x, y)[3];
            let junction_ink = source_pixel(x,y)[3] > 0 && case.junctions.iter().any(|junction| geometry_distance(point, *junction, *junction) <= 24.);
            if geometry_inside(point, &region.polygon) {
                if line > band && !junction_ink && coverage(x,y) < 250 { missed += 1; }
            } else if line > band && !junction_ink && alpha != 0 {leaked += 1;}
        }
    }
    for &[x,y] in &region.wash_samples {assert!(coverage(x,y) >= 250, "{} missed bottom wash at [{x},{y}]",case.name);}
    let leak_ceiling = region.known_leaks.get("gtk").copied().unwrap_or(0);
    assert!(leaked <= leak_ceiling, "{} {} leaked {leaked} unexpected pixels (ceiling {leak_ceiling})",case.name,region.side);
    if leak_ceiling > 0 {eprintln!("{} {} known leak: {leaked}/{leak_ceiling}; shrink or remove when improved",case.name,region.side);}
    let ceiling = region.known_misses.get("gtk").copied().unwrap_or(4);
    assert!(missed <= ceiling, "{} missed {missed} interior/tip/corner pixels (ceiling {ceiling})", case.name);
    if ceiling > 4 {eprintln!("{} {} known misses: {missed}/{ceiling}; shrink or remove the ceiling when improved",case.name,region.side);}
    let mut known_missing = 0;
    for centre in &region.centres {
        let covered = (-1..=1).any(|dy| (-1..=1).any(|dx| {
            let x = centre[0].round() as i32 + dx;let y = centre[1].round() as i32 + dy;
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            x >= 0 && y >= 0 && geometry_distance(p, *centre, *centre) <= 1.5 && geometry_inside(p, &region.polygon) && coverage(x as u32,y as u32) > 0
        }));
        if region.known_empty_centres.contains(centre) {known_missing += usize::from(!covered);}
        else {assert!(covered, "{} has no fill under centre line {centre:?}",case.name);}
    }
    let mut fringe_samples=0;let mut profile_errors=Vec::new();
    if !case.vector {
        for centre in region.centres.iter().filter(|centre|!region.known_empty_centres.contains(centre)) {
            for dy in -1..=1 {for dx in -1..=1 {
                let [x,y]=[centre[0].round() as i32+dx,centre[1].round() as i32+dy];
                let point=[x as f32+0.5,y as f32+0.5];
                if x<0||y<0||geometry_distance(point,*centre,*centre)>1.5
                    || ![[x as f32,y as f32],[x as f32+1.,y as f32],[x as f32,y as f32+1.],[x as f32+1.,y as f32+1.]]
                        .into_iter().all(|corner|geometry_inside(corner,&region.polygon)) {continue;}
                let source=source_pixel(x as u32,y as u32);
                if source[3]==0||source[3]==255 {continue;}
                let actual=sample(paint,x as u32,y as u32);
                let alpha_error=actual[3].abs_diff(255-source[3]);
                let line_alpha=f32::from(source[3])/255.;let ideal=1.-line_alpha;let coverage=f32::from(actual[3])/255.;
                let mut color_error=0;
                for background in [0.,255.] {for (channel,fill) in [217.,26.,13.].into_iter().enumerate() {
                    let over=|paint:f32,coverage:f32|(paint*coverage+f32::from(source[channel])*line_alpha*(1.-coverage)
                        +background*(1.-line_alpha)*(1.-coverage)).round() as u8;
                    color_error=color_error.max(over(f32::from(actual[channel]),coverage).abs_diff(over(fill,ideal)));
                }}
                profile_errors.push(alpha_error.max(color_error));
                fringe_samples+=1;
            }}
        }
    }
    if !region.known_empty_centres.is_empty() {eprintln!("{} {} known centre misses: {known_missing}/{}; remove only after all hosts cover them",case.name,region.side,region.known_empty_centres.len());}
    let known_probes = region.known_filled_probes.get("gtk").map(Vec::as_slice).unwrap_or(&[]);
    assert!(known_probes.iter().all(|index| *index < region.empty_probes.len()));
    for (index,point) in region.empty_probes.iter().enumerate() {assert!(sample(paint,point[0].floor() as u32,point[1].floor() as u32)[3] == 0 || leaked > 0 && leak_ceiling > 0 && known_probes.contains(&index), "{} {} filled the far side at {point:?}",case.name,region.side);}
    (fringe_samples,fringe_error_summary(&mut profile_errors))
}

fn capture_scribble(paint: &BTreeMap<TileKey, Vec<u8>>, [left,top,width,height]: [u32;4], path: &std::path::Path) {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in top..top + height {for x in left..left + width {rgba.extend_from_slice(&sample(paint,x,y));}}
    gtk::gdk::MemoryTexture::new(width as i32,height as i32,gtk::gdk::MemoryFormat::R8g8b8a8,&glib::Bytes::from_owned(rgba),width as usize*4).save_to_png(path).unwrap();
}
fn scribble_path(input: &mut RemoteInput, w: &Rc<Workspace>, points: &[[f32; 2]]) {
    ready(w);
    let matrix = state(w).camera.document_to_surface();let scale = w.area.scale_factor() as f32;
    let mut events = Vec::new();
    for (index, point) in points.iter().enumerate() {
        let p = gtk::graphene::Point::new((matrix[0] * point[0] + matrix[2] * point[1] + matrix[4]) / scale, (matrix[1] * point[0] + matrix[3] * point[1] + matrix[5]) / scale);
        let p = w.area.compute_point(&w.window, &p).unwrap();
        if index == 0 { events.push(serde_json::json!({"pen":"move", "point":[p.x(),p.y()]})); }
        events.push(serde_json::json!({"pen": if index == 0 { "down" } else { "move" }, "point": [p.x(), p.y()]}));
    }
    events.push(serde_json::json!({"pen":"up"}));input.perform(serde_json::Value::Array(events));ready(w);
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_fill_antialiased_edge_plates() {
    let app = native_test_app("art.capycanvas.FillEdgePlates");
    let output = std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());std::fs::create_dir_all(&output).unwrap();
    let mut input = RemoteInput::new().timeout_secs(30);input.ready();
    for theme in [Theme::Light, Theme::Dark] {fill_edge_plates(&app,&mut input,theme,&output);}
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_fill_scribble_geometry() {
    let sheet: ScribbleSheet = serde_json::from_str(include_str!("../../../tools/fixtures/fill-scribble.json")).unwrap();
    let app = native_test_app("art.capycanvas.FillScribbles");
    let output = std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());std::fs::create_dir_all(&output).unwrap();
    let mut input = RemoteInput::new().timeout_secs(30);input.ready();
    for theme in [Theme::Light, Theme::Dark] {
        fill_edge_plates(&app,&mut input,theme,&output);
        for paper in ["cold_press", "rough"] {
            scribble_sheet(&app,&mut input,theme,paper,&sheet,&output,false);
        }
    }
    input.finish();
}

fn scribble_sheet(app:&adw::Application,input:&mut RemoteInput,theme:Theme,paper:&str,sheet:&ScribbleSheet,output:&std::path::Path,all_areas:bool) {
    let mut project = new_drawing(sheet.size[0], sheet.size[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    assert_eq!(project.composition().color.depth, SampleDepth::U8);
    project.set_paper_texture(layer_core::paper::built_in_paper(paper).unwrap().texture.clone());project.set_paper_relief(100.);
    let w = Workspace::with_project(app, Some((project, None)));w.window.maximize();w.window.present();ready(&w);
    w.dispatch(UiAction::SetTheme { theme: Some(theme) });invoke(&w, CommandId::FitCanvas);
    w.dispatch(UiAction::SetColor { rgba: [0., 0., 0., 1.] });
    for case in sheet.cases.iter().filter(|case| case.paper == paper) {
        if case.vector {
            w.dispatch(UiAction::Layer { action: LayerAction::ReferenceSelection });
            w.dispatch(UiAction::Layer { action: LayerAction::NewVector });
            let session = ui_session(&w);let document = session.engine().document();
            assert!(document.working.occurrence.is_some_and(|layer| document.scene().vector_layer(layer).is_some()));
        }
        w.dispatch(UiAction::SelectBrush { id: case.preset });w.dispatch(UiAction::SetBrushSize { value: case.size });
        w.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0. });
        for path in &case.paths { scribble_path(input, &w, path); }
        if case.vector {
            let session = ui_session(&w);let document = session.engine().document();
            assert!(document.scene().vector_layer(document.working.occurrence.unwrap()).unwrap().paths().next().is_some());
        }
        if !case.eraser.is_empty() {
            let before = raster(&w);
            w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Eraser as u32 });
            w.dispatch(UiAction::SetBrushSize { value: case.gap as f32 });assert!(ui_session(&w).command(CommandId::Eraser).selected);scribble_path(input, &w, &case.eraser);
            assert_ne!(raster(&w), before, "the real eraser contact cuts the reference ink");
        }
    }
    let paper_layer=ui_session(&w).engine().document().bottom_paper().unwrap();
    w.dispatch(UiAction::Layer {action:LayerAction::Visibility {id:layer_ui::occurrence_token(paper_layer),value:false}});ready(&w);
    let reference=w.document_pixels(3).unwrap();
    gtk::gdk::MemoryTexture::new(reference.width as i32,reference.height as i32,gtk::gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(reference.bytes.clone()),reference.stride as usize)
        .save_to_png(output.join(format!("scribble-reference-raster-{paper}-{theme:?}.png"))).unwrap();
    invoke(&w,CommandId::Undo);ready(&w);
    assert!(ui_session(&w).engine().document().scene().visible(paper_layer));
    capture_ui(&w, output, &format!("scribble-reference-{paper}-{theme:?}.png"));
    w.dispatch(UiAction::Layer { action: LayerAction::ReferenceSelection });w.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } });
    let workspace = tool_settings_workspace(&w, &[CommandId::Fill], true, false);w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) });
    invoke(&w, CommandId::FitCanvas);invoke(&w, CommandId::Fill);invoke(&w, CommandId::SelectionReference);
    tool_controls_compact::select_group(&w, "close-gaps", 0);tool_controls_compact::select_group(&w, "region-edges", 0);
    w.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0. });w.dispatch(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.05 });
    w.dispatch(UiAction::SetBrushOpacity { value: 1. });
    assert!(state(&w).tool_settings.iter().any(|field| field.id == "grain_depth" && field.value == 0.));
    w.dispatch(UiAction::SetColor { rgba: [0.85, 0.1, 0.05, 1.] });
    let empty = pixels(&raster(&w));
    if all_areas {
        let layers=state(&w).layers.iter().map(|layer|layer.id).collect::<Vec<_>>();
        let active=state(&w).layers.iter().find(|layer|layer.editing).unwrap().id;
        let before=raster(&w);invoke(&w,CommandId::FlatAllAreas);committed(&w,&before);
        let rows=state(&w).layers;let flat=rows.iter().find(|layer|layer.editing).unwrap();
        assert_eq!(flat.label,"Flats");
        {let session=ui_session(&w);let document=session.engine().document();assert!(document.scene().paint_source(document.working.occurrence.unwrap()).is_some());}
        let position=rows.iter().position(|layer|layer.id==active).unwrap();
        assert_eq!(rows[position+1].id,flat.id);assert_eq!(rows.len(),layers.len()+1);
        let flats=pixels(&raster(&w));assert_eq!(sample(&flats,0,0)[3],0);
        if let Some(case)=sheet.cases.iter().find(|case|case.paper==paper && case.preset==1) {
            for region in &case.regions {
                let [x,y]=region.seed.map(|v|v.floor() as u32);let colour=sample(&flats,x,y);assert_eq!(colour[3],255);
                for dy in -2..=2 {for dx in -2..=2 {assert_eq!(sample(&flats,(x as i32+dx) as u32,(y as i32+dy) as u32),colour);}}
            }
            for x in 1814..=1818 {assert_eq!(sample(&flats,x,668)[3],255,"Shared G-Pen line middle has no gap");}
        }
        capture_scribble(&flats,[0,0,sheet.size[0],sheet.size[1]],&output.join(format!("scribble-flats-raster-{paper}-{theme:?}.png")));
        capture_ui(&w,output,&format!("scribble-flats-{paper}-{theme:?}.png"));
        invoke(&w,CommandId::Undo);ready(&w);assert_eq!(state(&w).layers.iter().map(|layer|layer.id).collect::<Vec<_>>(),layers);assert_eq!(pixels(&raster(&w)),empty);
        invoke(&w,CommandId::Redo);ready(&w);assert_eq!(pixels(&raster(&w)),flats);
        invoke(&w,CommandId::Undo);ready(&w);assert_eq!(pixels(&raster(&w)),empty);
        eprintln!("PASS {theme:?} {paper}: Flat All Areas placement, hard ownership, exterior, Undo and exact Redo");
        healthy(&w);w.window.destroy();pump(100);return;
    }
    let mut fringe_samples=0;let mut profiles=Vec::new();
    for case in sheet.cases.iter().filter(|case| case.paper == paper) {
        for region in &case.regions {
            let before = raster(&w);
            scribble_path(input, &w, &[region.seed, region.seed]);
            committed(&w, &before);
            capture_ui(&w, output, &format!("scribble-{}-{}-{paper}-{theme:?}.png", case.preset, region.side));
            let filled = pixels(&raster(&w));
            let [left, top, width, height] = case.bounds;
            capture_scribble(&filled,[0,0,sheet.size[0],sheet.size[1]],&output.join(format!("scribble-target-{}-{}-{paper}-{theme:?}.png",case.preset,region.side)));
            let tile_size = layer_core::raster::TILE_SIZE;let mut outside_cell = 0;
            for (key, bytes) in &filled {for (index, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
                let x = key.coordinate[0] * tile_size + index as u32 % tile_size;let y = key.coordinate[1] * tile_size + index as u32 / tile_size;
                if pixel[3] != 0 && !((x >= left && y >= top && x < left + width && y < top + height) || scribble_distance(case,region,[x as f32 + 0.5,y as f32 + 0.5]) <= case.size * 0.5 + 1.5) {outside_cell += 1;}
            }}
            let (samples,profile)=score_scribble(case, region, &filled, &reference, outside_cell);fringe_samples+=samples;
            profiles.push(serde_json::json!({"case":case.name,"side":region.side,"fractional_source_samples":samples,"fringe":profile}));
            invoke(&w, CommandId::Undo);ready(&w);
            assert_eq!(pixels(&raster(&w)), empty, "{} {} Undo restores exact empty target", case.name, region.side);
            eprintln!("PASS {theme:?} {paper} {} {}: {}° corner, {} px {} break, checked geometry bounds and exact Undo", case.name, region.side, case.angle, case.gap, case.direction);
        }
    }
    assert!(fringe_samples>0,"{paper} {theme:?} requires fractional source-alpha probes");
    std::fs::write(output.join(format!("scribble-fringes-{paper}-{theme:?}.json")),serde_json::to_vec_pretty(&profiles).unwrap()).unwrap();
    healthy(&w);w.window.destroy();pump(100);
}

#[test]
#[ignore = "private Wayland display, hardware GPU and --tablet"]
fn native_flat_all_areas_scribbles() {
    let sheet:ScribbleSheet=serde_json::from_str(include_str!("../../../tools/fixtures/fill-scribble.json")).unwrap();
    let app=native_test_app("art.capycanvas.FlatScribbles");
    let output=std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap());std::fs::create_dir_all(&output).unwrap();
    let mut input=RemoteInput::new().timeout_secs(30);input.ready();
    for theme in [Theme::Light,Theme::Dark] {for paper in ["cold_press","rough"] {
        scribble_sheet(&app,&mut input,theme,paper,&sheet,&output,true);
    }}
    input.finish();
}
