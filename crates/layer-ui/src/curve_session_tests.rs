#[test]
fn curve_key_repeat_commits_one_undo_with_matching_key_release() {
    let mut app=session(Platform::Gtk);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let control=app.state.layer_properties.controls.iter().find(|c|matches!(c.value,layer_core::EffectValue::Curve(_))).unwrap();
    let key=control.key.clone();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(vec![[0.,0.],[0.5,0.5],[1.,1.]])}}).unwrap();
    let epoch=app.state.layer_properties.epoch;
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer,key:key.clone(),epoch,index:Some(1)}}).unwrap();
    let before=app.engine.document().clone();let checkpoint=app.engine.checkpoint();
    let press=|key_event:&str,pressed,repeat|UiAction::Effect{action:EffectAction::CurveKey{layer,key:key.clone(),epoch,key_event:key_event.into(),pressed,repeat,modifiers:Modifiers::default()}};
    app.dispatch(press("ArrowUp",true,false)).unwrap();
    for _ in 0..5 {app.dispatch(press("ArrowUp",true,true)).unwrap();}
    assert_eq!(app.engine.checkpoint(),checkpoint);
    app.dispatch(press("ArrowLeft",false,false)).unwrap();
    assert_eq!(app.engine.checkpoint(),checkpoint);
    app.dispatch(press("ArrowUp",false,false)).unwrap();
    let after=app.engine.document().clone();assert_ne!(after.artwork,before.artwork);
    let layer_core::EffectValue::Curve(points)=after.scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key).unwrap() else{unreachable!()};
    assert!((points[1][1]-(0.5+6./255.)).abs()<1e-6);
    app.engine.undo().unwrap();assert_eq!(app.engine.document().artwork,before.artwork);
    app.engine.redo().unwrap();assert_eq!(app.engine.document().artwork,after.artwork);
}
#[test]
fn stale_curve_number_down_cannot_open_a_gesture_or_change_history() {
    let mut app=session(Platform::Gtk);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let control=app.state.layer_properties.controls.iter().find(|c|matches!(c.value,layer_core::EffectValue::Curve(_))).unwrap();
    let key=control.key.clone();let epoch=control.curve.as_ref().unwrap().epoch;
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    app.dispatch(UiAction::Effect{action:EffectAction::SelectPage{layer,page:"red".into()}}).unwrap();
    let before=app.engine.document().clone();let checkpoint=app.engine.checkpoint();
    app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase:ContactPhase::Down,action:Box::new(EffectAction::CurveNumber{layer,key,epoch,axis:crate::CurveAxis::Output,operation:NumericOperation::Value{value:0.7}})}}).unwrap();
    assert!(app.effect_gesture.is_none());assert_eq!(app.engine.checkpoint(),checkpoint);
    assert_eq!(app.engine.document(),&before);
}

#[test]
fn selecting_a_curves_owner_mask_does_not_publish_owner_pages_or_curve_controls() {
    let mut app = session(Platform::Gtk);
    app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let id = occurrence_token(app.engine.document().working.occurrence.unwrap());
    assert_eq!(app.state.layer_properties.pages.len(), 4);
    app.dispatch(UiAction::Layer { action: LayerAction::AddMask { id, replace: false } }).unwrap();
    app.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: true } }).unwrap();
    let layer_core::SourceTarget::Coverage(mask)=app.engine.document().active_target().unwrap() else {panic!("owner mask must be coverage")};
    let owner=occurrence_handle(id).unwrap();
    assert_eq!(app.engine.document().scene().mask(owner).unwrap().0.source,mask);
    assert_eq!(app.engine.document().working.occurrence,Some(owner));
    assert_eq!(app.state.layer_properties.layer, Some(id));
    assert!(app.state.layer_properties.pages.is_empty());
    assert!(app.state.layer_properties.page.is_none());
    assert!(app.state.layer_properties.controls.iter().all(|control| control.curve.is_none()));
    app.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: false } }).unwrap();
    assert_eq!(app.state.layer_properties.pages.len(), 4);
}

#[test]
fn quick_mask_properties_replace_owner_pages_and_invalidate_stale_curve_epoch() {
    let mut app = session(Platform::Gtk);
    app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let control = app.state.layer_properties.controls.iter().find(|control| control.curve.is_some()).unwrap();
    let key = control.key.clone();
    let epoch = app.state.layer_properties.epoch;
    let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
    invoke(&mut app, CommandId::QuickMask);
    assert_eq!(app.state.layer_properties.layer, Some(0));
    assert!(app.state.layer_properties.pages.is_empty());
    assert!(app.state.layer_properties.page.is_none());
    assert_ne!(app.state.layer_properties.epoch, epoch);
    let before = app.engine.document().clone();
    let revision=app.state.revision;let checkpoint=app.engine.checkpoint();
    let change=app.dispatch(UiAction::Effect { action: EffectAction::CurveSelectPoint { layer, key, epoch, index: Some(0) } }).unwrap();
    assert_eq!(change.regions,0);assert_eq!(app.state.revision,revision);assert_eq!(app.engine.checkpoint(),checkpoint);
    assert_eq!(app.engine.document(), &before);
    assert!(app.effect_gesture.is_none());
}

#[test]
fn unchanged_close_curve_contacts_and_numbers_preserve_bits_history_and_redo() {
    let mut app = session(Platform::Gtk);
    app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key = app.state.layer_properties.controls.iter().find(|control| control.curve.is_some()).unwrap().key.clone();
    let points = vec![[0., 0.], [0.4, 0.1], [0.4f32.next_up(), 0.12345679], [0.9, 0.7], [1., 1.]];
    let set = |points| UiAction::Effect { action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(points) } };
    app.dispatch(set(points.clone())).unwrap();
    let mut edited = points.clone();
    edited[2][1] = 0.3;
    app.dispatch(set(edited)).unwrap();
    invoke(&mut app, CommandId::Undo);
    let before = app.engine.document().clone();
    let checkpoint = app.engine.checkpoint();
    let epoch = app.state.layer_properties.epoch;
    let extent = [255., 255.];
    let point = [points[2][0] * extent[0], (1. - points[2][1]) * extent[1]];
    for offset in [[0., 0.], [3., 2.]] {
        let point = [point[0] + offset[0], point[1] + offset[1]];
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            app.dispatch(UiAction::Effect { action: EffectAction::CurveContact { layer, key: key.clone(), epoch, phase, point, extent, pick_radius: None } }).unwrap();
            assert!(app.engine.document().artwork == before.artwork, "an unchanged contact preserves the exact curve");
        }
    }
    for axis in [crate::CurveAxis::Input, crate::CurveAxis::Output] {
        let curve = app.state.layer_properties.controls.iter().find(|control| control.key == key).unwrap().curve.as_ref().unwrap();
        let value = match axis { crate::CurveAxis::Input => curve.input.as_ref().unwrap().value, crate::CurveAxis::Output => curve.output.as_ref().unwrap().value };
        for operation in [NumericOperation::Value { value }, NumericOperation::Format] {
            for phase in [ContactPhase::Down, ContactPhase::Up] {
                app.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::CurveNumber { layer, key: key.clone(), epoch, axis, operation: operation.clone() }) } }).unwrap();
                assert_eq!(app.engine.document().artwork, before.artwork);
            }
        }
    }
    assert_eq!(app.engine.checkpoint(), checkpoint);
    assert!(app.engine.can_redo());
    invoke(&mut app, CommandId::Redo);
    let effect = app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap();
    assert_eq!(effect.value(&key), Some(&layer_core::EffectValue::Curve(vec![[0., 0.], [0.4, 0.1], [0.4f32.next_up(), 0.3], [0.9, 0.7], [1., 1.]])));
}

#[test]
fn close_curve_output_edits_and_vertical_keys_preserve_input_bits() {
    let mut app = session(Platform::Gtk);
    app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key = app.state.layer_properties.controls.iter().find(|control| control.curve.is_some()).unwrap().key.clone();
    let points = vec![[0., 0.], [0.4, 0.1], [0.4f32.next_up(), 0.12345679], [0.9, 0.7], [1., 1.]];
    app.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(points.clone()) } }).unwrap();
    for numeric in [true, false] {
        let epoch = app.state.layer_properties.epoch;
        app.dispatch(UiAction::Effect { action: EffectAction::CurveSelectPoint { layer, key: key.clone(), epoch, index: Some(2) } }).unwrap();
        if numeric {
            app.dispatch(UiAction::Effect { action: EffectAction::CurveNumber { layer, key: key.clone(), epoch, axis: crate::CurveAxis::Output, operation: NumericOperation::Value { value: 127.5 } } }).unwrap();
        } else {
            for pressed in [true, false] {
                app.dispatch(UiAction::Effect { action: EffectAction::CurveKey { layer, key: key.clone(), epoch, key_event: "ArrowUp".into(), pressed, repeat: false, modifiers: Modifiers::default() } }).unwrap();
            }
        }
        let layer_value = app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap();
        let layer_core::EffectValue::Curve(edited) = layer_value.value(&key).unwrap() else { panic!("curve required") };
        assert_eq!(edited[2][0].to_bits(), points[2][0].to_bits());
        assert_ne!(edited[2][1], points[2][1]);
        invoke(&mut app, CommandId::Undo);
        assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key), Some(&layer_core::EffectValue::Curve(points.clone())));
    }
}

#[test]
fn generic_properties_number_gesture_commits_once_and_cancel_noop_preserve_redo() {
    let mut app=session(Platform::Gtk);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"brightness_contrast".into()}}).unwrap();
    let control=app.state.layer_properties.controls.iter().find(|c|matches!(c.value,layer_core::EffectValue::Number(_))).unwrap();
    let key=control.key.clone();let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let layer_core::EffectValue::Number(initial)=control.value else{unreachable!()};
    let gesture=|phase,operation|UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::Number{layer,key:key.clone(),operation})}};
    let before=app.engine.document().clone();let checkpoint=app.engine.checkpoint();
    app.dispatch(gesture(ContactPhase::Down,NumericOperation::Value{value:f64::from(initial)})).unwrap();
    assert!(app.effect_gesture.is_some());
    for position in [0.6,0.7,0.8] {app.dispatch(gesture(ContactPhase::Move,NumericOperation::Position{position})).unwrap();}
    assert_eq!(app.engine.checkpoint(),checkpoint);
    assert_ne!(app.engine.document().artwork,before.artwork);
    app.dispatch(gesture(ContactPhase::Up,NumericOperation::Position{position:0.8})).unwrap();
    let after=app.engine.document().clone();
    app.engine.undo().unwrap();assert_eq!(app.engine.document().artwork,before.artwork);
    app.engine.redo().unwrap();assert_eq!(app.engine.document().artwork,after.artwork);
    app.engine.undo().unwrap();let checkpoint=app.engine.checkpoint();
    app.dispatch(gesture(ContactPhase::Down,NumericOperation::Value{value:f64::from(initial)})).unwrap();
    app.dispatch(gesture(ContactPhase::Move,NumericOperation::Position{position:0.65})).unwrap();
    app.dispatch(gesture(ContactPhase::Cancel,NumericOperation::Value{value:f64::from(initial)})).unwrap();
    assert!(app.effect_gesture.is_none());assert_eq!(app.engine.checkpoint(),checkpoint);
    assert_eq!(app.engine.document().artwork,before.artwork);
    app.dispatch(gesture(ContactPhase::Down,NumericOperation::Value{value:f64::from(initial)})).unwrap();
    app.dispatch(gesture(ContactPhase::Up,NumericOperation::Value{value:f64::from(initial)})).unwrap();
    assert_eq!(app.engine.checkpoint(),checkpoint);
    app.engine.redo().unwrap();assert_eq!(app.engine.document().artwork,after.artwork);
}

#[test]
fn queued_curve_contact_release_then_key_uses_the_same_published_epoch() {
    let mut app=session(Platform::Android);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
    let original=vec![[0.,0.],[0.5,0.5],[1.,1.]];
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(original.clone())}}).unwrap();
    let epoch=app.state.layer_properties.epoch;
    for phase in [ContactPhase::Down,ContactPhase::Up] {
        app.dispatch(UiAction::Effect{action:EffectAction::CurveContact{layer,key:key.clone(),epoch,phase,point:[127.5,127.5],extent:[255.,255.],pick_radius:None}}).unwrap();
    }
    assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(original.clone())));
    for pressed in [true,false] {
        app.dispatch(UiAction::Effect{action:EffectAction::CurveKey{layer,key:key.clone(),epoch,key_event:"ArrowUp".into(),pressed,repeat:false,modifiers:Modifiers::default()}}).unwrap();
    }
    let value=app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key).unwrap();
    let layer_core::EffectValue::Curve(points)=value else{unreachable!()};
    assert!((points[1][1]-(0.5+1./255.)).abs()<f32::EPSILON,"queued key must edit rather than be rejected as stale");
    invoke(&mut app,CommandId::Undo);assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(original.clone())));
    for pressed in [true,false] {app.dispatch(UiAction::Effect{action:EffectAction::CurveKey{layer,key:key.clone(),epoch,key_event:"ArrowUp".into(),pressed,repeat:false,modifiers:Modifiers::default()}}).unwrap();}
    assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(original)));
    assert!(app.engine.can_redo(),"external Undo still invalidates the old published epoch");
}

#[test]
fn queued_curve_numeric_axis_change_keeps_the_published_epoch_for_each_gesture() {
    let mut app=session(Platform::Android);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
    let original=vec![[0.,0.],[0.5,0.5],[1.,1.]];
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(original.clone())}}).unwrap();
    let epoch=app.state.layer_properties.epoch;
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer,key:key.clone(),epoch,index:Some(1)}}).unwrap();
    let gesture=|phase,axis,value|UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::CurveNumber{layer,key:key.clone(),epoch,axis,operation:NumericOperation::Value{value}})}};
    app.dispatch(gesture(ContactPhase::Down,crate::CurveAxis::Output,0.5)).unwrap();
    app.dispatch(gesture(ContactPhase::Move,crate::CurveAxis::Output,0.6)).unwrap();
    app.dispatch(gesture(ContactPhase::Up,crate::CurveAxis::Output,0.6)).unwrap();
    app.dispatch(gesture(ContactPhase::Down,crate::CurveAxis::Input,0.5)).unwrap();
    assert!(app.effect_gesture.is_some(),"next native key gesture must retain its published control epoch");
    app.dispatch(gesture(ContactPhase::Move,crate::CurveAxis::Input,0.55)).unwrap();
    app.dispatch(gesture(ContactPhase::Up,crate::CurveAxis::Input,0.55)).unwrap();
    let get=|app:&UiSession<Recorder>|app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key).unwrap().clone();
    assert_eq!(get(&app),layer_core::EffectValue::Curve(vec![[0.,0.],[0.55,0.6],[1.,1.]]));
    invoke(&mut app,CommandId::Undo);assert_eq!(get(&app),layer_core::EffectValue::Curve(vec![[0.,0.],[0.5,0.6],[1.,1.]]));
    invoke(&mut app,CommandId::Undo);assert_eq!(get(&app),layer_core::EffectValue::Curve(original));
    app.dispatch(gesture(ContactPhase::Down,crate::CurveAxis::Input,0.5)).unwrap();
    assert!(app.effect_gesture.is_none(),"external Undo must refuse the original native epoch");
    assert!(app.engine.can_redo());
}

#[test]
fn removing_an_interior_curve_point_clears_selection_instead_of_selecting_its_neighbor() {
    for detached in [false,true] {
        let mut app=session(Platform::Android);
        app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
        let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
        let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
        let original=vec![[0.,0.],[0.25,0.2],[0.75,0.8],[1.,1.]];
        app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(original.clone())}}).unwrap();
        let epoch=app.state.layer_properties.epoch;
        app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer,key:key.clone(),epoch,index:Some(1)}}).unwrap();
        if detached {
            for (phase,point) in [(ContactPhase::Down,[63.75,204.]),(ContactPhase::Move,[63.75,340.]),(ContactPhase::Up,[63.75,340.])] {
                app.dispatch(UiAction::Effect{action:EffectAction::CurveContact{layer,key:key.clone(),epoch,phase,point,extent:[255.,255.],pick_radius:None}}).unwrap();
            }
        } else {
            app.dispatch(UiAction::Effect{action:EffectAction::CurveRemoveAt{layer,key:key.clone(),epoch,point:[63.75,204.],extent:[255.,255.],point_count:None,first_point:None,pick_radius:None}}).unwrap();
        }
        let control=app.state.layer_properties.controls.iter().find(|c|c.key==key).unwrap();
        assert_eq!(control.value,layer_core::EffectValue::Curve(vec![[0.,0.],[0.75,0.8],[1.,1.]]));
        assert_eq!(control.curve.as_ref().unwrap().selected,None,"removed point must not retarget the surviving neighbor (detached={detached})");
        invoke(&mut app,CommandId::Undo);
        assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(original)));
    }
}

#[test]
fn queued_empty_curve_double_tap_preserves_the_first_insert_and_removes_only_published_points() {
    let mut app=session(Platform::Android);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
    let epoch=app.state.layer_properties.epoch;
    let contact=|phase|UiAction::Effect{action:EffectAction::CurveContact{layer,key:key.clone(),epoch,phase,point:[127.5,127.5],extent:[255.,255.],pick_radius:None}};
    app.dispatch(contact(ContactPhase::Down)).unwrap();
    app.dispatch(contact(ContactPhase::Up)).unwrap();
    let inserted=app.engine.document().artwork.clone();
    let checkpoint=app.engine.checkpoint();
    let remove=|point_count|UiAction::Effect{action:EffectAction::CurveRemoveAt{layer,key:key.clone(),epoch,point:[127.5,127.5],extent:[255.,255.],point_count,first_point:None,pick_radius:None}};
    app.dispatch(remove(Some(2))).unwrap();
    assert_eq!(app.engine.document().artwork,inserted);
    assert_eq!(app.engine.checkpoint(),checkpoint,"stale first-tap count must add no history");
    invoke(&mut app,CommandId::Undo);
    assert_eq!(app.state.layer_properties.controls.iter().find(|c|c.key==key).unwrap().value,layer_core::EffectValue::Curve(vec![[0.,0.],[1.,1.]]));
    invoke(&mut app,CommandId::Redo);
    for point_count in [Some(3),None] {
        let epoch=app.state.layer_properties.epoch;
        app.dispatch(UiAction::Effect{action:EffectAction::CurveRemoveAt{layer,key:key.clone(),epoch,point:[127.5,127.5],extent:[255.,255.],point_count,first_point:None,pick_radius:None}}).unwrap();
        assert_eq!(app.state.layer_properties.controls.iter().find(|c|c.key==key).unwrap().value,layer_core::EffectValue::Curve(vec![[0.,0.],[1.,1.]]));
        invoke(&mut app,CommandId::Undo);
        assert_eq!(app.engine.document().artwork,inserted);
    }
}

#[test]
fn language_refresh_preserves_curve_page_selected_knot_epoch_and_redo() {
    let mut app=session(Platform::Gtk);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    app.dispatch(UiAction::Effect{action:EffectAction::SelectPage{layer,page:"red".into()}}).unwrap();
    let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
    let points=vec![[0.,0.],[0.4,0.12345679],[1.,1.]];
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(points.clone())}}).unwrap();
    let mut changed=points;changed[1][1]=0.7;
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(changed)}}).unwrap();
    invoke(&mut app,CommandId::Undo);
    let epoch=app.state.layer_properties.epoch;
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer,key:key.clone(),epoch,index:Some(1)}}).unwrap();
    let before=app.engine.document().clone();let checkpoint=app.engine.checkpoint();
    let coordinate=app.state.layer_properties.controls.iter().find(|c|c.key==key).unwrap().curve.as_ref().unwrap().output.clone();
    assert!(app.set_localization(Localizer::shared(UiLanguage::Japanese)));
    assert_eq!(app.state.layer_properties.page.as_deref(),Some("red"));
    assert_eq!(app.state.layer_properties.epoch,epoch);
    let curve=app.state.layer_properties.controls.iter().find(|c|c.key==key).unwrap().curve.as_ref().unwrap();
    assert_eq!(curve.selected,Some(1));assert_eq!(curve.output,coordinate);
    assert_eq!(app.engine.document(),&before);assert_eq!(app.engine.checkpoint(),checkpoint);assert!(app.engine.can_redo());
}

#[test]
fn curve_and_numeric_contacts_are_busy_until_their_native_release() {
    let mut app=session(Platform::Gtk);
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(vec![[0.,0.],[0.5,0.5],[1.,1.]])}}).unwrap();
    let epoch=app.state.layer_properties.epoch;
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer,key:key.clone(),epoch,index:Some(1)}}).unwrap();
    for pressed in [true,false] {
        app.dispatch(UiAction::Effect{action:EffectAction::CurveKey{layer,key:key.clone(),epoch,key_event:"ArrowUp".into(),pressed,repeat:false,modifiers:Modifiers::default()}}).unwrap();
        assert_eq!(app.localization_input_busy(),pressed);
    }
    let epoch=app.state.layer_properties.epoch;
    for phase in [ContactPhase::Down,ContactPhase::Up] {
        app.dispatch(UiAction::Effect{action:EffectAction::CurveContact{layer,key:key.clone(),epoch,phase,point:[127.5,127.5],extent:[255.,255.],pick_radius:None}}).unwrap();
        assert_eq!(app.localization_input_busy(),phase==ContactPhase::Down);
    }
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"brightness_contrast".into()}}).unwrap();
    let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let control=app.state.layer_properties.controls.iter().find(|c|matches!(c.value,layer_core::EffectValue::Number(_))).unwrap();
    let key=control.key.clone();let layer_core::EffectValue::Number(value)=control.value else{unreachable!()};
    for phase in [ContactPhase::Down,ContactPhase::Up] {
        app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::Number{layer,key:key.clone(),operation:NumericOperation::Value{value:f64::from(value)}})}}).unwrap();
        assert_eq!(app.localization_input_busy(),phase==ContactPhase::Down);
    }
}

#[test]
fn queued_curve_removal_after_the_hosts_own_cancel_uses_the_same_published_epoch() {
    for escape in [false,true] {
        let mut app=session(Platform::Ios);
        app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
        let layer=occurrence_token(app.engine.document().working.occurrence.unwrap());
        let key=app.state.layer_properties.controls.iter().find(|c|c.curve.is_some()).unwrap().key.clone();
        let original=vec![[0.,0.],[0.5,0.5],[1.,1.]];
        app.dispatch(UiAction::Effect{action:EffectAction::Set{layer,key:key.clone(),value:layer_core::EffectValue::Curve(original.clone())}}).unwrap();
        let epoch=app.state.layer_properties.epoch;
        let checkpoint=app.engine.checkpoint();
        let contact=|phase|UiAction::Effect{action:EffectAction::CurveContact{layer,key:key.clone(),epoch,phase,point:[127.5,127.5],extent:[255.,255.],pick_radius:None}};
        for phase in [ContactPhase::Down,ContactPhase::Up,ContactPhase::Down] {app.dispatch(contact(phase)).unwrap();}
        app.dispatch(if escape {UiAction::Effect{action:EffectAction::CurveKey{layer,key:key.clone(),epoch,key_event:"Escape".into(),pressed:true,repeat:false,modifiers:Modifiers::default()}}} else {contact(ContactPhase::Cancel)}).unwrap();
        assert_eq!(app.engine.checkpoint(),checkpoint,"unchanged contacts add no history (escape={escape})");
        app.dispatch(UiAction::Effect{action:EffectAction::CurveRemoveAt{layer,key:key.clone(),epoch,point:[127.5,127.5],extent:[255.,255.],point_count:Some(3),first_point:None,pick_radius:None}}).unwrap();
        assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(vec![[0.,0.],[1.,1.]])),
            "a double-tap removal queued after the host cancels its own contact is not stale (escape={escape})");
        invoke(&mut app,CommandId::Undo);
        assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key),Some(&layer_core::EffectValue::Curve(original)));
    }
}

#[test]
fn paint_keeps_the_curves_editor_and_undoing_its_edit_on_the_same_layer_retires_it() {
    let mut app=session(Platform::Gtk);
    let paint=occurrence_token(app.engine.document().working.occurrence.unwrap());
    app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
    let curves=occurrence_token(app.engine.document().working.occurrence.unwrap());
    let key=app.state.layer_properties.controls.iter().find(|c|matches!(c.value,layer_core::EffectValue::Curve(_))).unwrap().key.clone();
    let selected=|app:&UiSession<Recorder>|app.state.layer_properties.controls.iter().find(|c|c.key==key).and_then(|c|c.curve.as_ref()).and_then(|curve|curve.selected);
    layer(&mut app,LayerAction::Select{id:paint,mask:false});
    let painted=app.engine.document().revision;
    pen_at(&mut app,1,PenPhase::Down,[400.,400.]);pen_at(&mut app,2,PenPhase::Move,[420.,410.]);pen_at(&mut app,3,PenPhase::Up,[440.,420.]);
    app.frame(4,4).unwrap();
    assert_ne!(app.engine.document().revision,painted,"the fixture paints");
    layer(&mut app,LayerAction::Select{id:curves,mask:false});
    let epoch=app.state.layer_properties.epoch;
    let revision=app.engine.document().revision;
    app.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();app.frame(5,5).unwrap();
    assert_ne!(app.engine.document().revision,revision,"undoing the stroke changes the document");
    assert_eq!(app.state.layer_properties.layer,Some(curves));
    assert_eq!(app.state.layer_properties.epoch,epoch,"paint elsewhere leaves the curves editor's inputs unchanged");
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer:curves,key:key.clone(),epoch,index:Some(1)}}).unwrap();
    assert_eq!(selected(&app),Some(1),"an edit captured before the paint still applies");
    app.dispatch(UiAction::Effect{action:EffectAction::Set{layer:curves,key:key.clone(),value:layer_core::EffectValue::Curve(vec![[0.,0.],[0.5,0.6],[1.,1.]])}}).unwrap();
    let epoch=app.state.layer_properties.epoch;
    app.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();app.frame(6,6).unwrap();
    assert_eq!(app.state.layer_properties.layer,Some(curves));
    assert_ne!(app.state.layer_properties.epoch,epoch,"undoing the curve on the same layer retires captured edits");
    app.dispatch(UiAction::Effect{action:EffectAction::CurveSelectPoint{layer:curves,key:key.clone(),epoch,index:Some(2)}}).unwrap();
    assert_ne!(selected(&app),Some(2),"a stale edit is refused");
}

#[test]
fn curve_double_tap_uses_shared_positional_pick_across_effects_brush_and_calibration() {
    use crate::{
        BrushSettingsAction, CurveEditorAction, CurveEditorTarget,
        CURVE_PICK_RADIUS_FINGER, CURVE_PICK_RADIUS_PRECISE, PenInput,
    };

    #[derive(Clone, Copy, Debug)]
    enum Backend { Effects, BrushInput, Calibration }

    let extent = [255.0_f32, 255.0_f32];
    let to_plot = |p: [f32; 2]| [p[0] * extent[0], (1.0 - p[1]) * extent[1]];

    for backend in [Backend::Effects, Backend::BrushInput, Backend::Calibration] {
        let mut app = session(Platform::Android);
        let mut layer = 0u64;
        let mut key = String::new();
        match backend {
            Backend::Effects => {
                app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
                layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
                key = app.state.layer_properties.controls.iter().find(|c| c.curve.is_some()).unwrap().key.clone();
            }
            Backend::BrushInput => {
                app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            }
            Backend::Calibration => {
                invoke(&mut app, CommandId::PenTilt);
            }
        }

        let set_points = |app: &mut UiSession<Recorder>, pts: Vec<[f32; 2]>| {
            match backend {
                Backend::Effects => {
                    app.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(pts) } }).unwrap();
                }
                Backend::BrushInput => {
                    app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: pts } }).unwrap();
                }
                Backend::Calibration => {
                    let id = app.state.tilt_calibration.as_ref().unwrap().panel.id;
                    app.dispatch(UiAction::CurveEditor { target: CurveEditorTarget::Tilt { id }, action: CurveEditorAction::Reset }).unwrap();
                    let epoch = app.state.tilt_calibration.as_ref().unwrap().panel.editor.controls.epoch;
                    for pt in pts.into_iter().skip(1).take_while(|p| p[0] < 1.0) {
                        let plot = to_plot(pt);
                        app.dispatch(UiAction::CurveEditor { target: CurveEditorTarget::Tilt { id }, action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: plot, extent, pick_radius: Some(CURVE_PICK_RADIUS_PRECISE), contact: None } }).unwrap();
                        app.dispatch(UiAction::CurveEditor { target: CurveEditorTarget::Tilt { id }, action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Up, point: plot, extent, pick_radius: Some(CURVE_PICK_RADIUS_PRECISE), contact: None } }).unwrap();
                    }
                }
            }
        };
        let get_state = |app: &UiSession<Recorder>| -> (u64, Vec<[f32; 2]>) {
            match backend {
                Backend::Effects => {
                    let c = app.state.layer_properties.controls.iter().find(|c| c.key == key).unwrap();
                    let pts = match &c.value { layer_core::EffectValue::Curve(p) => p.clone(), _ => unreachable!() };
                    (app.state.layer_properties.epoch, pts)
                }
                Backend::BrushInput => {
                    let p = app.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
                    (p.curve.controls.epoch, p.curve.points.clone())
                }
                Backend::Calibration => {
                    let e = &app.state.tilt_calibration.as_ref().unwrap().panel.editor;
                    (e.controls.epoch, e.points.clone())
                }
            }
        };
        let next_serial = std::cell::Cell::new(0u64);
        let active_id = std::cell::Cell::new(None::<crate::ContactId>);
        let active_offer = std::cell::Cell::new(None::<crate::ControlRef>);
        let offer_for = |app: &mut UiSession<Recorder>| -> Option<crate::ControlRef> {
            match backend {
                Backend::Effects => Some(
                    app.test_controls()
                        .find_action(
                            crate::ControlSurface::LayerProperties,
                            &UiAction::CurveEditor {
                                target: CurveEditorTarget::Effect { layer, key: key.clone() },
                                action: CurveEditorAction::Reset,
                            },
                        )
                        .unwrap(),
                ),
                Backend::BrushInput => Some(
                    app.test_controls()
                        .find_action(
                            crate::ControlSurface::BrushSettings,
                            &UiAction::CurveEditor {
                                target: CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() },
                                action: CurveEditorAction::Reset,
                            },
                        )
                        .unwrap(),
                ),
                Backend::Calibration => None,
            }
        };
        let curve_target = |app: &UiSession<Recorder>| match backend {
            Backend::Effects => CurveEditorTarget::Effect { layer, key: key.clone() },
            Backend::BrushInput => CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() },
            Backend::Calibration => CurveEditorTarget::Tilt { id: app.state.tilt_calibration.as_ref().unwrap().panel.id },
        };
        let send_contact = |app: &mut UiSession<Recorder>, epoch: u64, phase: ContactPhase, point: [f32; 2], pick_radius: Option<f32>| {
            let id = match phase {
                ContactPhase::Down => {
                    let serial = next_serial.get() + 1;
                    next_serial.set(serial);
                    let id = crate::ContactId::new(1, std::num::NonZeroU64::new(serial).unwrap());
                    active_id.set(Some(id));
                    id
                }
                ContactPhase::Move => active_id.get().expect("active press"),
                ContactPhase::Up | ContactPhase::Cancel => active_id.take().expect("active press"),
            };
            let target = curve_target(app);
            match backend {
                Backend::Effects | Backend::BrushInput => {
                    let inner = UiAction::CurveEditor {
                        target,
                        action: CurveEditorAction::Contact { epoch, phase, point, extent, pick_radius, contact: None },
                    };
                    let wrapped = match phase {
                        ContactPhase::Down => {
                            let offer = offer_for(app).unwrap();
                            active_offer.set(Some(offer));
                            ControlInput::down(offer, id, 0, inner)
                        }
                        ContactPhase::Move => ControlInput::moved(id, inner),
                        ContactPhase::Up => {
                            active_offer.set(None);
                            ControlInput::up(id, inner)
                        }
                        ContactPhase::Cancel => {
                            active_offer.set(None);
                            ControlInput::cancel(id)
                        }
                    };
                    app.dispatch(wrapped).unwrap();
                }
                Backend::Calibration => {
                    let action = CurveEditorAction::Contact { epoch, phase, point, extent, pick_radius, contact: Some(id) };
                    app.dispatch(UiAction::CurveEditor { target, action }).unwrap();
                }
            }
        };
        let send_remove = |app: &mut UiSession<Recorder>, epoch: u64, point: [f32; 2], point_count: Option<usize>, first_point: Option<[f32; 2]>, pick_radius: Option<f32>| {
            let id = active_id.take().expect("active press");
            let target = curve_target(app);
            match backend {
                Backend::Effects | Backend::BrushInput => {
                    let offer = active_offer.take().unwrap_or_else(|| offer_for(app).unwrap());
                    let remove = UiAction::CurveEditor {
                        target: target.clone(),
                        action: CurveEditorAction::RemoveAt { epoch, point, extent, point_count, first_point, pick_radius, contact: None },
                    };
                    let up = UiAction::CurveEditor {
                        target,
                        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Up, point, extent, pick_radius, contact: None },
                    };
                    app.dispatch(ControlInput::double_tap(offer, remove, Some(ControlInput::Up { id, action: Box::new(up) }))).unwrap();
                }
                Backend::Calibration => {
                    let action = CurveEditorAction::RemoveAt { epoch, point, extent, point_count, first_point, pick_radius, contact: Some(id) };
                    app.dispatch(UiAction::CurveEditor { target, action }).unwrap();
                }
            }
        };

        set_points(&mut app, vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]);
        let (epoch, initial) = get_state(&app);
        let knot = to_plot(initial[1]);
        let off10 = [knot[0] + 10.0, knot[1]];

        send_contact(&mut app, epoch, ContactPhase::Down, knot, Some(CURVE_PICK_RADIUS_PRECISE));
        send_contact(&mut app, epoch, ContactPhase::Up, knot, Some(CURVE_PICK_RADIUS_PRECISE));
        send_contact(&mut app, epoch, ContactPhase::Down, off10, Some(CURVE_PICK_RADIUS_PRECISE));
        send_remove(&mut app, epoch, off10, Some(initial.len()), Some(knot), Some(CURVE_PICK_RADIUS_PRECISE));
        assert_eq!(get_state(&app).1, initial, "{backend:?}: mouse/pen 10 pt must not remove");

        send_contact(&mut app, epoch, ContactPhase::Down, knot, Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Up, knot, Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Down, off10, Some(CURVE_PICK_RADIUS_FINGER));
        send_remove(&mut app, epoch, off10, Some(initial.len()), Some(knot), Some(CURVE_PICK_RADIUS_FINGER));
        assert_eq!(get_state(&app).1.len(), 2, "{backend:?}: finger 10 pt removes interior knot");
        match backend {
            Backend::Effects => {
                invoke(&mut app, CommandId::Undo);
                assert_eq!(get_state(&app).1, initial, "Effects single undo restores curve after double-tap removal");
            }
            Backend::BrushInput => {
                app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
                assert_eq!(get_state(&app).1, initial, "BrushInput single undo restores curve after double-tap removal");
            }
            Backend::Calibration => {}
        }

        set_points(&mut app, vec![[0.0, 0.0], [1.0, 1.0]]);
        let (epoch, _) = get_state(&app);
        for pt in [[80.0, 160.0], [120.0, 120.0]] {
            send_contact(&mut app, epoch, ContactPhase::Down, pt, Some(CURVE_PICK_RADIUS_FINGER));
            send_contact(&mut app, epoch, ContactPhase::Up, pt, Some(CURVE_PICK_RADIUS_FINGER));
        }
        assert_eq!(get_state(&app).1.len(), 4, "{backend:?}: two empty spots 40 pt apart insert 2 and remove 0");

        set_points(&mut app, vec![[0.0, 0.0], [120.0 / 255.0, 0.5], [132.0 / 255.0, 0.5], [1.0, 1.0]]);
        let (epoch, neighbors) = get_state(&app);
        let a = to_plot(neighbors[1]);
        let near_b = [a[0] + 10.0, a[1]];
        send_contact(&mut app, epoch, ContactPhase::Down, a, Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Up, a, Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Down, near_b, Some(CURVE_PICK_RADIUS_FINGER));
        send_remove(&mut app, epoch, near_b, Some(neighbors.len()), Some(a), Some(CURVE_PICK_RADIUS_FINGER));
        assert_eq!(get_state(&app).1, neighbors, "{backend:?}: second tap closer to neighbor B must never remove A or B");

        let ep = to_plot([0.0, 0.0]);
        send_contact(&mut app, epoch, ContactPhase::Down, ep, Some(CURVE_PICK_RADIUS_FINGER));
        send_remove(&mut app, epoch, ep, Some(neighbors.len()), Some(ep), Some(CURVE_PICK_RADIUS_FINGER));
        assert_eq!(get_state(&app).1, neighbors, "{backend:?}: endpoints cannot be removed");

        send_contact(&mut app, epoch, ContactPhase::Down, a, Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Move, [a[0], a[1] - 20.0], Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Cancel, [a[0], a[1] - 20.0], Some(CURVE_PICK_RADIUS_FINGER));
        assert_eq!(get_state(&app).1, neighbors, "{backend:?}: cancelled second contact leaves knots intact");

        set_points(&mut app, vec![[0.0, 0.0], [1.0, 1.0]]);
        let (epoch, _) = get_state(&app);
        send_contact(&mut app, epoch, ContactPhase::Down, [127.5, 127.5], Some(CURVE_PICK_RADIUS_FINGER));
        send_contact(&mut app, epoch, ContactPhase::Up, [127.5, 127.5], Some(CURVE_PICK_RADIUS_FINGER));
        let after_insert = get_state(&app).1;
        let cp = app.engine.checkpoint();
        send_contact(&mut app, epoch, ContactPhase::Down, [137.5, 127.5], Some(CURVE_PICK_RADIUS_FINGER));
        send_remove(&mut app, epoch, [137.5, 127.5], Some(2), Some([127.5, 127.5]), Some(CURVE_PICK_RADIUS_FINGER));
        assert_eq!(get_state(&app).1, after_insert, "{backend:?}: stale first-tap count preserves first insert");
        if matches!(backend, Backend::Effects) {
            assert_eq!(app.engine.checkpoint(), cp, "stale count adds zero extra history");
        }
    }
}

#[test]
fn pen_down_finishes_installed_effect_numbers_and_preserves_other_drawing_edits() {
    let pen_ev = |app: &UiSession<Recorder>, tool, phase, seq| layer_engine::PenEvent {
        surface_position: layer_core::Point { x: 16.0, y: 16.0 },
        pressure: if phase == PenPhase::Down { 1.0 } else { 0.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        timestamp_ns: seq * 10_000_000,
        sequence: seq,
        device_id: 1,
        tool,
        phase,
        flags: layer_engine::SampleFlags::PRIMARY,
        view_revision: app.state.camera.revision,
    };

    for tool in [layer_engine::ToolKind::Pen, layer_engine::ToolKind::Eraser] {
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "brightness_contrast".into() } }).unwrap();
        let control = app.state.layer_properties.controls.iter().find(|c| matches!(c.value, layer_core::EffectValue::Number(_))).unwrap();
        let key = control.key.clone();
        let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
        let layer_core::EffectValue::Number(initial) = control.value else { unreachable!() };
        let gesture = |phase, operation| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Number { layer, key: key.clone(), operation }) },
        };
        let undo0 = app.engine.undo_len();
        app.dispatch(gesture(ContactPhase::Down, NumericOperation::Value { value: f64::from(initial) })).unwrap();
        app.dispatch(gesture(ContactPhase::Move, NumericOperation::Position { position: 0.75 })).unwrap();
        assert!(app.effect_gesture.is_some());
        let at_mid = app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key).cloned();

        app.pen(pen_ev(&app, tool, PenPhase::Down, 1));
        assert!(app.effect_gesture.is_none(), "{tool:?}: installed effect number must finish at pen Down");
        assert_eq!(app.engine.undo_len(), undo0 + 1, "{tool:?}: installed effect number committed at pen Down");
        app.dispatch(gesture(ContactPhase::Move, NumericOperation::Position { position: 0.25 })).unwrap();
        app.dispatch(gesture(ContactPhase::Up, NumericOperation::Position { position: 0.25 })).unwrap();
        assert_eq!(app.engine.document().scene().effect(occurrence_handle(layer).unwrap()).unwrap().value(&key).cloned(), at_mid);
        app.pen(pen_ev(&app, tool, PenPhase::Cancel, 2));
    }

    for tool in [layer_engine::ToolKind::Mouse, layer_engine::ToolKind::Finger] {
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "brightness_contrast".into() } }).unwrap();
        let control = app.state.layer_properties.controls.iter().find(|c| matches!(c.value, layer_core::EffectValue::Number(_))).unwrap();
        let key = control.key.clone();
        let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
        let layer_core::EffectValue::Number(initial) = control.value else { unreachable!() };
        let gesture = |phase, operation| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Number { layer, key: key.clone(), operation }) },
        };
        let undo0 = app.engine.undo_len();
        app.dispatch(gesture(ContactPhase::Down, NumericOperation::Value { value: f64::from(initial) })).unwrap();
        app.dispatch(gesture(ContactPhase::Move, NumericOperation::Position { position: 0.75 })).unwrap();
        app.pen(pen_ev(&app, tool, PenPhase::Down, 1));
        assert!(app.effect_gesture.is_some(), "{tool:?}: non-pen Down must not finish installed effect number");
        assert_eq!(app.engine.undo_len(), undo0);
        app.pen(pen_ev(&app, tool, PenPhase::Cancel, 2));
    }

    {
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "brightness_contrast".into() } }).unwrap();
        let (layer, key, initial) = app.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { layer, control, .. } => match control.value {
                layer_core::EffectValue::Number(v) => Some((*layer, control.key.clone(), v)),
                _ => None,
            },
            _ => None,
        }).unwrap();
        let gesture = |phase, operation| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Number { layer, key: key.clone(), operation }) },
        };
        app.dispatch(gesture(ContactPhase::Down, NumericOperation::Value { value: f64::from(initial) })).unwrap();
        app.dispatch(gesture(ContactPhase::Move, NumericOperation::Position { position: 0.75 })).unwrap();
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Down, 1));
        assert!(app.effect_gesture.is_some(), "filter trial gesture must stay open at pen Down");
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Cancel, 2));
    }

    {
        let mut app = session(Platform::Gtk);
        app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
        let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
        let key = app.state.layer_properties.controls.iter().find(|c| c.curve.is_some()).unwrap().key.clone();
        let epoch = app.state.layer_properties.epoch;
        app.dispatch(UiAction::Effect {
            action: EffectAction::CurveContact { layer, key, epoch, phase: ContactPhase::Down, point: [127.5, 127.5], extent: [255.0, 255.0], pick_radius: None },
        }).unwrap();
        assert!(app.effect_gesture.is_some());
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Down, 1));
        assert!(app.effect_gesture.is_some(), "installed effect curve must stay open at pen Down");
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Cancel, 2));
    }

    {
        let mut app = session(Platform::Gtk);
        let layer = occurrence_token(app.engine.document().working.occurrence.unwrap());
        app.dispatch(UiAction::Effect {
            action: EffectAction::Gesture { phase: ContactPhase::Down, action: Box::new(EffectAction::LayerOpacity { layer, opacity: 0.5 }) },
        }).unwrap();
        assert!(app.effect_gesture.is_some());
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Down, 1));
        assert!(app.effect_gesture.is_some(), "layer opacity gesture must stay open at pen Down");
        app.pen(pen_ev(&app, layer_engine::ToolKind::Pen, PenPhase::Cancel, 2));
    }
}
