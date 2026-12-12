use super::fixture::OwnerFixture;
use layer_ui::{BindingScope, CommandId, DocumentRequest, HostRequestKind, KeyChord, Platform, ShortcutAction, ShortcutDefinition, ToolCategory, ToolFamily, UiAction};

const F12: u32 = 0xffc9;

fn tool_in(category: &ToolCategory) -> UiAction {
    match category {
        ToolCategory::ShapesRulers => UiAction::Invoke { command: CommandId::Ruler },
        ToolCategory::MoveTransform => UiAction::Invoke { command: CommandId::Move },
        ToolCategory::Retouching => UiAction::CycleTool { family: ToolFamily::Retouch },
        other => panic!("pick a tool for {other:?}"),
    }
}

fn presented(owner: &OwnerFixture, kind: &HostRequestKind) -> bool {
    match kind {
        HostRequestKind::Document { request: DocumentRequest::New } => owner.session().new_drawing_view().is_some(),
        HostRequestKind::Document { request: DocumentRequest::Properties } => owner.session().document_properties().is_some(),
        _ => false,
    }
}

fn press(definition: &ShortcutDefinition) -> Result<(), String> {
    let mut owner = OwnerFixture::new([1200, 800]);
    owner.turn();
    if let BindingScope::Tools { categories } = &definition.scope && !categories.contains(&ToolCategory::Drawing) {
        owner.dispatch(tool_in(&categories[0]));
    }
    let mut settings = owner.session().state().settings.clone();
    settings.shortcuts.insert(definition.id.clone(), vec![KeyChord { key: "f12".into(), command: false, shift: false, alt: false }]);
    owner.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) });
    owner.turn();
    let before = owner.keys_handled();
    owner.key(F12, "", true);
    owner.key(F12, "", false);
    owner.finish_host_requests(|_| ());
    owner.turn();
    if owner.keys_handled() == before { return Err(format!("{}: the owner did not take the key", definition.id)); }
    let unserviced: Vec<_> = owner.session().state().requests.iter().filter(|request| !presented(&owner, &request.kind)).map(|request| &request.kind).collect();
    if unserviced.is_empty() { Ok(()) } else { Err(format!("{}: the owner left {unserviced:?} unserviced", definition.id)) }
}

#[test]
fn act0_every_shortcut_action_reaches_its_handler_through_the_owner() {
    let definitions: Vec<_> = layer_ui::shortcut_definitions(Platform::Gtk)
        .filter(|definition| !matches!(definition.action, ShortcutAction::Gallery { .. }))
        .collect();
    let lanes = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let failures: Vec<String> = std::thread::scope(|scope| {
        definitions.chunks(definitions.len().div_ceil(lanes))
            .map(|chunk| scope.spawn(move || chunk.iter().filter_map(|definition| press(definition).err()).collect::<Vec<_>>()))
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|lane| lane.join().unwrap())
            .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
