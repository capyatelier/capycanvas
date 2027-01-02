use super::*;
use crate::{DestinationFingerprint, Localizer, Platform, UiLanguage};

fn fp(byte: u8) -> DestinationFingerprint {
    DestinationFingerprint {
        bytes: 1024 + u64::from(byte),
        sha256: format!("{:064x}", byte),
    }
}

fn drawing(folder: FolderId, path: &str, name: &str, stack: Option<&str>, modified_ms: u64) -> GalleryDrawing {
    GalleryDrawing {
        id: GalleryRef {
            folder: folder.clone(),
            entry: GalleryEntryId::new(path).unwrap(),
        },
        name: name.into(),
        stack: stack.map(str::to_owned),
        canvas_size: Some([4096, 3072]),
        modified_ms,
        bytes: 4096,
        cloud: CloudState::Local,
        on_this_device: folder == FolderId::fallback(),
        open_tab: None,
        deleted_ms: None,
        original_stack: None,
        has_import_report: false,
        has_import_notes: false,
        importing: false,
    }
}

#[test]
fn naming_validates_cross_platform_rules_and_collisions() {
    let en = Localizer::shared(UiLanguage::English);
    assert_eq!(validate_name("Harbour at dusk").unwrap(), "Harbour at dusk");
    assert_eq!(validate_name("   ").unwrap_err(), NameError::Empty);
    assert_eq!(validate_name("a/b").unwrap_err(), NameError::InvalidCharacters);
    assert_eq!(validate_name("a\\b").unwrap_err(), NameError::InvalidCharacters);
    assert_eq!(validate_name("a:b").unwrap_err(), NameError::InvalidCharacters);
    assert_eq!(validate_name("a*b?").unwrap_err(), NameError::InvalidCharacters);
    assert_eq!(validate_name("a\nb").unwrap_err(), NameError::InvalidCharacters);
    assert_eq!(validate_name(".hidden").unwrap_err(), NameError::LeadingDot);
    assert_eq!(validate_name("trailing.").unwrap_err(), NameError::TrailingDotOrSpace);
    assert_eq!(validate_name("trailing ").unwrap_err(), NameError::TrailingDotOrSpace);
    assert_eq!(validate_name("CON").unwrap_err(), NameError::Reserved);
    assert_eq!(validate_name("lpt1.txt").unwrap_err(), NameError::Reserved);
    assert_eq!(validate_name(&"a".repeat(MAX_NAME_BYTES + 1)).unwrap_err(), NameError::TooLong);
    assert!(!NameError::Reserved.message(&en).is_empty());

    assert_eq!(
        validate_drawing_name("harbour", &["Harbour"], None).unwrap_err(),
        NameError::AlreadyExists { name: "harbour".into() }
    );
    assert_eq!(validate_drawing_name("harbour", &["Harbour"], Some("Harbour")).unwrap(), "harbour");
    assert_eq!(
        validate_drawing_name("Cat", &["cat", "Cat"], Some("cat")).unwrap_err(),
        NameError::AlreadyExists { name: "Cat".into() }
    );
    assert_eq!(
        validate_stack_name("Commissions", &["commissions"], None).unwrap_err(),
        NameError::StackExists { name: "Commissions".into() }
    );
    assert_eq!(
        validate_stack_name("Studies", &["studies", "Studies"], Some("studies")).unwrap_err(),
        NameError::StackExists { name: "Studies".into() }
    );

    assert_eq!(
        validate_drawing_name("CAFÉ", &["café"], None).unwrap_err(),
        NameError::AlreadyExists { name: "CAFÉ".into() }
    );
    assert_eq!(validate_drawing_name("CAFÉ", &["café"], Some("café")).unwrap(), "CAFÉ");
    assert_eq!(
        validate_drawing_name("STRASSE", &["Straße"], None).unwrap_err(),
        NameError::AlreadyExists { name: "STRASSE".into() }
    );
    assert_eq!(
        validate_stack_name("CAFÉ", &["café"], None).unwrap_err(),
        NameError::StackExists { name: "CAFÉ".into() }
    );
    assert_eq!(unique_name("Harbour", &["Harbour", "harbour 2"]), "Harbour 3");
    assert_eq!(unique_name("CAFÉ", &["café", "Café 2"]), "CAFÉ 3");
    assert_eq!(next_untitled_number(&[], &en), 1);
    assert_eq!(next_untitled_number(&["Untitled 1", "untitled 2"], &en), 3);
    assert_eq!(next_untitled_name(&["Untitled 1", "untitled 2"], &en), "Untitled 3");
    assert_eq!(conflict_copy_name("Harbour", "iPad", &[]), "Harbour (iPad)");
    assert_eq!(conflict_copy_name("Harbour", "iPad", &["Harbour (iPad)"]), "Harbour (iPad) 2");
    assert_eq!(sanitize_name("..bad:name/file*.capy.", "Drawing"), "bad name file");
    assert_eq!(sanitize_name("CON.capy", "Drawing"), "Drawing");
}

#[test]
fn conflict_policy_never_merges_and_restores_deleted_open_drawings() {
    let a = fp(1);
    let b = fp(2);
    assert_eq!(resolve_open_conflict(false, Some(&a), &FileObservation::Present(a.clone())), OpenConflictAction::UseOpenTab);
    assert_eq!(resolve_open_conflict(false, Some(&a), &FileObservation::Present(b.clone())), OpenConflictAction::ReloadRemoteDropUndo);
    assert_eq!(resolve_open_conflict(true, Some(&a), &FileObservation::Present(b.clone())), OpenConflictAction::KeepLocalDirty);
    assert_eq!(resolve_open_conflict(true, Some(&a), &FileObservation::Missing), OpenConflictAction::UseOpenTab);
    assert_eq!(resolve_open_conflict(false, Some(&a), &FileObservation::Unreadable), OpenConflictAction::DeferOffline);
}

#[test]
fn trash_retention_is_30_days_lenient_and_clock_safe() {
    let raw = br#"{"entries":{"a.capy":{"deleted_ms":1000,"original_stack":"Studies","future":1},"bad":"nope"},"unknown":true}"#;
    let mut index = TrashIndex::parse_lenient(raw).expect("valid envelope parses");
    assert_eq!(index.deleted_ms("a.capy"), Some(1000));
    assert_eq!(index.original_stack("a.capy"), Some("Studies"));
    assert_eq!(index.deleted_ms("missing.capy"), None);
    assert_eq!(index.record_if_missing("missing.capy", 9999), (9999, true));
    assert_eq!(index.record_if_missing("missing.capy", 12345), (9999, false));
    assert!(TrashIndex::parse_lenient(b"{broken").is_none());
    assert!(TrashIndex::parse_lenient(b"{}").is_none());

    let now = 1000 + GALLERY_TRASH_RETENTION_MS;
    assert_eq!(expired_trash_files([("old.capy", 1000), ("fresh.capy", 1001), ("future.capy", now + 500)], now), vec!["old.capy"]);
    assert!(expired_trash_files([("old.capy", 5000)], 1000).is_empty());

    assert_eq!(
        restore_target("Fern", Some("Studies"), &["Fern"]),
        (Some("Studies".into()), "Fern 2".into())
    );
}

#[test]
fn last_view_reopens_the_gallery_place_or_the_canvas_and_starts_fresh_installs_at_the_gallery_root() {
    let art = FolderId("added-art".into());
    let folder = |id: FolderId, role| GalleryFolder { id, role, kind: GalleryFolderKind::OnDevice, access: GalleryAccessState::Ready };
    let studies = GalleryRoute::Stack { name: "Studies".into() };
    let mut left = GalleryState {
        screen: ScreenMode::Gallery,
        active_location: Some(art.clone()),
        route: studies.clone(),
        ..Default::default()
    };
    let saved = left.last_view();
    assert_eq!(saved, LastView::Gallery { location: Some(art.clone()), route: studies.clone() });
    let mut reopened = GalleryState::default();
    reopened.open_last_view(&saved);
    assert_eq!((reopened.screen, reopened.active_location.clone(), reopened.route.clone()), (ScreenMode::Gallery, Some(art.clone()), studies.clone()));

    left.screen = ScreenMode::Canvas;
    assert_eq!(left.last_view(), LastView::Canvas);
    reopened.open_last_view(&LastView::Canvas);
    assert_eq!(reopened.screen, ScreenMode::Canvas);

    let mut fresh = GalleryState::default();
    fresh.open_last_view(&LastView::default());
    assert_eq!((fresh.screen, fresh.active_location, fresh.route), (ScreenMode::Gallery, None, GalleryRoute::Root));

    assert!(saved.validate().is_ok());
    assert!(LastView::Gallery { location: Some(FolderId("a/b".into())), route: GalleryRoute::Root }.validate().is_err());
    assert!(LastView::Gallery { location: None, route: GalleryRoute::Stack { name: " ".into() } }.validate().is_err());

    let mut listed = GalleryState {
        screen: ScreenMode::Gallery,
        folders: vec![folder(FolderId::primary(), FolderRole::Primary), folder(art.clone(), FolderRole::Custom)],
        drawings: vec![drawing(art.clone(), "Studies/Fern.capy", "Fern", Some("Studies"), 10)],
        ..Default::default()
    };
    listed.open_last_view(&saved);
    listed.prune_selection();
    assert_eq!((listed.active_location.clone(), listed.route.clone()), (Some(art.clone()), studies.clone()));
    listed.folders.retain(|folder| folder.id != art);
    listed.prune_selection();
    assert_eq!((listed.active_location, listed.route), (None, GalleryRoute::Root));
}

#[test]
fn gallery_state_merges_fallback_folders_stacks_and_hides_empty_trash() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        folders: vec![
            GalleryFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::ICloudDrive,
                access: GalleryAccessState::Ready,
            },
            GalleryFolder {
                id: FolderId::fallback(),
                role: FolderRole::Fallback,
                kind: GalleryFolderKind::OnDevice,
                access: GalleryAccessState::Ready,
            },
        ],
        drawings: vec![
            drawing(FolderId::primary(), "A.capy", "A", None, 200),
            drawing(FolderId::fallback(), "Local.capy", "Local", None, 300),
            drawing(FolderId::primary(), "Work/P1.capy", "P1", Some("Work"), 150),
            drawing(FolderId::fallback(), "Work/P2.capy", "P2", Some("Work"), 250),
        ],
        ..Default::default()
    };

    let items = state.visible_items();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].name(), "Local");
    assert_eq!(items[1].name(), "Work");
    assert_eq!(items[2].name(), "A");
    let GalleryItem::Stack(stack) = &items[1] else { panic!("expected stack") };
    assert_eq!(stack.count, 2);
    assert!(stack.has_on_this_device);

    let caps = GalleryCapabilities { show_in_files: true, share_files: true, folder_picker: true, photo_picker: false };
    let local_menu = state.item_context_menu(&items[0], Platform::Mac, caps, &en);
    assert!(local_menu.sections.iter().flatten().any(|item| item.label == "Move to iCloud Drive"));
    assert!(local_menu.sections.iter().flatten().any(|item| item.label == "Show in Finder"));

    let primary_menu = state.item_context_menu(&items[2], Platform::Windows, caps, &en);
    assert!(!primary_menu.sections.iter().flatten().any(|item| item.label == "Move to iCloud Drive"));
    assert!(primary_menu.sections.iter().flatten().any(|item| item.label == "Show in Explorer"));

    let mut deleted = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 100);
    deleted.deleted_ms = Some(400);
    state.drawings.push(deleted);
    assert_eq!(state.visible_items(), items, "Recently deleted is not a folder of the drawings folder");

    state.toggle_select_mode();
    let local_id = GalleryRef { folder: FolderId::fallback(), entry: GalleryEntryId::new("Local.capy").unwrap() };
    state.toggle_select(local_id);
    let actions = state.selection_actions(caps, &en);
    assert!(actions.iter().any(|a| a.kind == GalleryBulkActionKind::MoveToPrimary && a.label == "Move to iCloud Drive"));
}

#[test]
fn gallery_command_is_placed_in_every_built_in_workspace_menu_and_shortcut() {
    use crate::{CommandId, HeaderItem, HeaderZone, Panel, ToolbarControl, WorkspacePreset};
    let gallery_control = ToolbarControl::Command { command: CommandId::Gallery };
    assert!(!crate::BubbleSource::tears_without_hold(gallery_control));
    assert_eq!(crate::FILE_MENU.sections[0][0], CommandId::Gallery);
    for platform in Platform::ALL {
        let defs = crate::shortcuts::definitions(platform);
        let (_, section) = defs.iter().find(|(d, _)| d.id == CommandId::Gallery.shortcut_id()).expect("Gallery shortcut");
        assert_eq!(*section, crate::shortcuts::ShortcutSection::File);
        let chords = crate::shortcuts::defaults(&CommandId::Gallery.shortcut_id());
        assert_eq!(chords.len(), 1, "{platform:?}");
        assert!(chords[0].available(platform), "shortcut must be available on {platform:?}");
        assert_eq!(chords[0].key, "g");
        assert!(chords[0].command && chords[0].shift && !chords[0].alt);

        let sketch = WorkspacePreset::Painter.layout(platform);
        let left: Vec<_> = sketch.header.zones[HeaderZone::Left.index()].iter().map(|e| e.item).collect();
        let capy_pos = left.iter().position(|i| *i == HeaderItem::Capy).unwrap();
        let gallery_pos = left.iter().position(|i| *i == HeaderItem::Tool { control: gallery_control }).unwrap();
        assert_eq!(gallery_pos, capy_pos + 1, "Sketch puts Gallery right of Capy on {platform:?}");
        if platform != Platform::Mac {
            let menu_pos = left.iter().position(|i| *i == HeaderItem::Menu).unwrap();
            assert_eq!(gallery_pos + 1, menu_pos, "Sketch puts Gallery left of Menu on {platform:?}");
            assert!(left[gallery_pos].joins_bar() && left[menu_pos].joins_bar());
        }

        let paint = WorkspacePreset::Illustrator.layout(platform);
        let paint_cmds: Vec<_> = paint.panel(Panel::Commands).unwrap().tiles().iter().map(|t| t.control).collect();
        assert_eq!(paint_cmds[0], gallery_control);
        if CommandId::OneFingerDrag.available_on(platform) {
            assert_eq!(paint_cmds[1], ToolbarControl::Command { command: CommandId::OneFingerDrag });
        } else {
            assert_eq!(paint_cmds[1], ToolbarControl::Divider);
        }

        let photo = WorkspacePreset::Photographer.layout(platform);
        let photo_cmds: Vec<_> = photo.panel(Panel::Commands).unwrap().tiles().iter().map(|t| t.control).collect();
        assert_eq!(photo_cmds[0], gallery_control);
        assert_eq!(photo_cmds[1], ToolbarControl::Command { command: CommandId::NewDocument });
    }
}

#[test]
fn unsaved_gallery_and_external_drawings_both_ask_before_closing() {
    use crate::{BeginSource, DocumentRequest, HostRequestKind, LayerAction, Place, UiSession, session::test_support::{Recorder, layer, session}};
    let place = Place::Gallery {
        reference: GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new("Study.capy").unwrap(),
        },
        path: None,
    };
    let mut gallery_session = UiSession::from_project(
        Recorder::default(),
        session(Platform::Gtk).engine().document().clone(),
        BeginSource::Bound { place, fingerprint: crate::DestinationFingerprint::read(&b"g"[..]).unwrap() },
        [500, 400],
        Platform::Gtk,
    ).unwrap();
    layer(&mut gallery_session, LayerAction::New { group: false, clipped: false });
    assert!(gallery_session.state().document_file.modified);
    gallery_session.request_document_close().unwrap(); gallery_session.poll_document_close();
    assert!(!gallery_session.state().document_file.close_ready);
    assert!(gallery_session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ConfirmClose { .. } })));

    let mut external_session = session(Platform::Gtk);
    layer(&mut external_session, LayerAction::New { group: false, clipped: false });
    external_session.request_document_close().unwrap(); external_session.poll_document_close();
    assert!(!external_session.state().document_file.close_ready);
    assert!(external_session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ConfirmClose { .. } })));

    let legacy_manifest = br#"{"generation":1,"drawings":[],"active":0,"clean_exit":true,"restoring":[],"blocked":[],"last_screen":"gallery"}"#;
    let parsed = crate::SessionManifest::parse(legacy_manifest).unwrap();
    assert!(parsed.clean_exit);
    let serialized = serde_json::to_string(&parsed).unwrap();
    assert!(!serialized.contains("last_screen"));
}

#[test]
fn save_folder_policy_and_localized_folder_labels() {
    let en = Localizer::shared(UiLanguage::English);
    let de = Localizer::shared(UiLanguage::German);
    let ja = Localizer::shared(UiLanguage::Japanese);

    assert_eq!(GalleryFolderKind::Documents { folder_name: None }.label(&en), "Documents");
    assert_eq!(GalleryFolderKind::Documents { folder_name: None }.label(&de), "Dokumente");
    assert_eq!(GalleryFolderKind::Documents { folder_name: None }.label(&ja), "書類");
    assert_eq!(
        GalleryFolderKind::Documents { folder_name: Some("Dokumente".into()) }.label(&en),
        "Dokumente"
    );
    assert_eq!(GalleryFolderKind::OnDevice.label(&en), "App storage");
    assert_eq!(GalleryFolderKind::ICloudDrive.label(&en), "iCloud Drive");
    assert_eq!(GalleryFolderKind::Browser.label(&en), "Browser storage");

    let mut state = GalleryState {
        folders: vec![
            GalleryFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::Documents { folder_name: Some("Dokumente".into()) },
                access: GalleryAccessState::Unreachable,
            },
            GalleryFolder {
                id: FolderId::fallback(),
                role: FolderRole::Fallback,
                kind: GalleryFolderKind::OnDevice,
                access: GalleryAccessState::Ready,
            },
        ],
        ..Default::default()
    };

    assert_eq!(state.save_folder_id(), FolderId::fallback());
    assert_eq!(state.move_to_primary_label(&en), None);
    let banner = state.banner_view(&en).expect("unreachable notice");
    assert_eq!(
        banner.text,
        "Can’t reach Dokumente. New drawings are saved in App storage for now."
    );

    state.folders[0].access = GalleryAccessState::ReadOnly;
    assert_eq!(state.save_folder_id(), FolderId::fallback());
    assert_eq!(state.move_to_primary_label(&en), None);

    state.folders[0].access = GalleryAccessState::SafariEvictionRisk;
    assert_eq!(state.save_folder_id(), FolderId::primary());

    state.folders[0].access = GalleryAccessState::Ready;
    assert_eq!(state.save_folder_id(), FolderId::primary());
    assert_eq!(state.save_folder_in(Some(&FolderId("removed".into()))), FolderId::primary());
    let added_ro = FolderId("added-ro".into());
    state.folders.push(GalleryFolder { id: added_ro.clone(), role: FolderRole::Custom, kind: GalleryFolderKind::Added { label: "RO".into(), place: None }, access: GalleryAccessState::ReadOnly });
    assert_eq!(state.save_folder_in(Some(&added_ro)), added_ro);
    assert_eq!(state.move_to_primary_label(&en).as_deref(), Some("Move to Dokumente"));
    assert!(state.banner_view(&en).is_none());

    for kind in [GalleryFolderKind::OnDevice, GalleryFolderKind::Browser] {
        let no_fallback = GalleryState {
            folders: vec![GalleryFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind,
                access: GalleryAccessState::Unreachable,
            }],
            ..Default::default()
        };
        let banner = no_fallback.banner_view(&en).expect("unreachable banner without fallback");
        assert_eq!(
            banner.text,
            "Can’t reach your drawings. Save a copy elsewhere to keep changes."
        );
        assert_eq!(banner.actions.len(), 1);
        assert_eq!(banner.actions[0].kind, GalleryBannerActionKind::Retry);
    }
}

#[test]
fn pending_tiles_list_until_their_saved_drawing_supersedes_them() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities::default();
    let mut state = GalleryState { listed: true, ..Default::default() };

    let pending_id = GalleryRef::pending(FolderId::primary(), DrawingKey::new(7).unwrap());
    assert!(pending_id.is_pending());
    state.pending_drawings.push(GalleryDrawing {
        id: pending_id.clone(),
        name: "Untitled 1".into(),
        stack: None,
        canvas_size: Some([1200, 900]),
        modified_ms: 500,
        bytes: 0,
        cloud: CloudState::Local,
        on_this_device: false,
        open_tab: Some(7),
        deleted_ms: None,
        original_stack: None,
        has_import_report: false,
        has_import_notes: false,
        importing: false,
    });
    let view = state.view(caps, true, &en);
    assert_eq!(view.items.len(), 1);
    assert_eq!(view.items[0].name(), "Untitled 1");
    assert_eq!(state.existing_names_in_scope(None, None), vec!["Untitled 1"]);
    assert!(state.existing_names_in_scope(Some(&FolderId("other".into())), None).is_empty());

    let mut saved = drawing(FolderId::primary(), "Untitled 1.capy", "Untitled 1", None, 600);
    saved.open_tab = Some(7);
    state.drawings.push(saved);
    let deduped = state.view(caps, true, &en);
    assert_eq!(deduped.items.len(), 1, "saved drawing supersedes pending tile for the same tab");
}

#[test]
fn only_an_empty_recently_deleted_shows_an_empty_state() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities::default();
    let shows_empty_state = |state: &GalleryState, route: &GalleryRoute| {
        let view = GalleryState { route: route.clone(), ..state.clone() }.view(caps, false, &en);
        assert!(view.items.is_empty(), "{route:?} has nothing in it");
        view.empty
    };
    let mut nothing_open = GalleryState { listed: true, discarded: Some(Ok(Vec::new())), ..Default::default() };
    let mut open = drawing(FolderId::fallback(), "Open.capy", "Open", None, 600);
    open.open_tab = Some(3);
    let mut drawing_open = GalleryState { drawings: vec![open], active_location: Some(FolderId::primary()), ..nothing_open.clone() };
    assert!(!shows_empty_state(&GalleryState::default(), &GalleryRoute::Trash), "an unlisted Recently deleted shows nothing yet");
    for state in [&nothing_open, &drawing_open] {
        assert!(!shows_empty_state(state, &GalleryRoute::Root), "the top level shows nothing in the middle");
        assert!(shows_empty_state(state, &GalleryRoute::Trash), "Recently deleted shows its empty view");
        for discarded in [None, Some(Err("storage".into()))] {
            assert!(!shows_empty_state(&GalleryState { discarded, ..state.clone() }, &GalleryRoute::Trash), "half a list is never called empty");
        }
    }
    for state in [&mut nothing_open, &mut drawing_open] {
        state.subdirectories = ["Sketches", "Studies", "Studies/Faces"].map(|path| (FolderId::primary(), path.to_owned())).to_vec();
    }
    for folder in ["Sketches", "Studies/Faces"] {
        let route = GalleryRoute::Stack { name: folder.into() };
        assert!(!shows_empty_state(&nothing_open, &route), "{folder} shows nothing in the middle");
        assert!(!shows_empty_state(&drawing_open, &route), "{folder} shows nothing in the middle with a drawing open");
    }
}

#[test]
fn gallery_command_and_bar_tiles_hide_when_host_has_no_gallery_backend() {
    use crate::{
        ApplicationMenu, CommandId, HeaderItem, HostRequestKind, Modifiers, ToolbarControl,
        UiAction, UiInput,
    };
    let gallery_control = ToolbarControl::Command { command: CommandId::Gallery };
    let gallery_action = UiAction::Invoke { command: CommandId::Gallery };

    let mut s = crate::session::test_support::session(Platform::Web);
    s.restore_workspace_layout(
        &crate::WorkspacePreset::Painter.layout(Platform::Web),
        crate::LayoutChange::Restored,
    )
    .unwrap();
    assert!(s.command(CommandId::Gallery).enabled);
    assert!(
        s.header_view()
            .model
            .entries()
            .any(|entry| entry.item == HeaderItem::Tool { control: gallery_control }),
        "Painter header includes Gallery when available"
    );
    let change = s.set_gallery_available(false);
    assert_ne!(change.regions & crate::regions::COMMANDS, 0);
    assert!(!s.command(CommandId::Gallery).enabled);
    assert!(s.dispatch(gallery_action.clone()).is_err());
    assert!(s.state().requests.is_empty());

    let file_menu = s.application_menu(ApplicationMenu::File);
    assert!(
        file_menu
            .sections
            .iter()
            .flatten()
            .all(|item| item.action.as_ref() != Some(&gallery_action)),
        "File menu must omit Gallery when host has no gallery backend"
    );

    let _ = s
        .input(UiInput::Key {
            key: "g".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers { command: true, shift: true, alt: false },
            editing: false,
            divider: None,
        })
        .unwrap();
    assert!(
        s.state()
            .requests
            .iter()
            .all(|req| !matches!(req.kind, HostRequestKind::Gallery { .. })),
        "Primary+Shift+G must do nothing when host has no gallery backend"
    );

    let header = s.header_view();
    assert!(
        header
            .model
            .entries()
            .all(|entry| entry.item != HeaderItem::Tool { control: gallery_control }),
        "header projection must hide the Gallery tile when unavailable"
    );

    let mut inherited = crate::session::test_support::session(Platform::Web);
    inherited.inherit_window_state(&s).unwrap();
    assert!(!inherited.state().gallery_available);
    assert!(!inherited.command(CommandId::Gallery).enabled);

    let mut phone_session = crate::session::test_support::session(Platform::Android);
    phone_session
        .restore_workspace_layout(
            &crate::WorkspacePreset::Painter.layout(Platform::Android),
            crate::LayoutChange::Restored,
        )
        .unwrap();
    phone_session.set_viewport([412.0, 891.0], [412, 891]).unwrap();
    let strip = |s: &crate::UiSession<_>| s.phone_menu().expect("phone menu").strip.into_iter().map(|item| item.action).collect::<Vec<_>>();
    assert_eq!(strip(&phone_session)[..2], [Some(UiAction::Invoke { command: CommandId::ZenMode }), Some(gallery_action.clone())]);
    let _ = phone_session.set_gallery_available(false);
    assert_eq!(strip(&phone_session)[0], Some(UiAction::Invoke { command: CommandId::ZenMode }), "Capy's menu keeps Capy first and hides Gallery when unavailable");
    assert!(!strip(&phone_session).contains(&Some(gallery_action)));
}

fn importable(path: &str, stack: Option<&str>, modified_ms: u64) -> GalleryImportable {
    GalleryImportable {
        id: GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new(path).unwrap() },
        stack: stack.map(str::to_owned),
        modified_ms,
        bytes: 2048,
        cloud: CloudState::Local,
        preview_size: None,
    }
}

#[test]
fn importable_files_list_after_drawings_offer_only_import_and_stay_out_of_selection_counts_and_trash() {
    let en = Localizer::shared(UiLanguage::English);
    let mut deleted = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 50);
    deleted.deleted_ms = Some(60);
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        listed: true,
        folders: vec![GalleryFolder {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None },
            access: GalleryAccessState::Ready,
        }],
        drawings: vec![drawing(FolderId::primary(), "A.capy", "A", None, 100), drawing(FolderId::primary(), "Work/P1.capy", "P1", Some("Work"), 90), deleted],
        importables: vec![
            importable("Harbour.psd", None, 900),
            importable("Sky.JPG", None, 950),
            importable("Work/Leaf.clip", Some("Work"), 10),
        ],
        ..Default::default()
    };

    let items = state.visible_items();
    assert_eq!(items.iter().map(GalleryItem::name).collect::<Vec<_>>(), ["A", "Work", "Sky.JPG", "Harbour.psd"]);
    let GalleryItem::Importable(harbour) = &items[3] else { panic!("expected an importable tile") };
    assert_eq!(harbour.badge(), "PSD");
    assert!(harbour.layered());
    let GalleryItem::Importable(sky) = &items[2] else { panic!("expected an importable tile") };
    assert_eq!(sky.badge(), "JPG");
    assert!(!sky.layered());
    assert_eq!(gallery_item_a11y_label(&items[3], &en), "Harbour.psd, file to import");
    let GalleryItem::Stack(work) = &items[1] else { panic!("expected the Work folder") };
    assert_eq!(work.count, 2);

    let caps = GalleryCapabilities { show_in_files: true, share_files: true, folder_picker: true, photo_picker: false };
    let menu = state.item_context_menu(&items[3], Platform::Gtk, caps, &en);
    let entries: Vec<_> = menu.sections.iter().flatten().map(|item| (item.label.as_str(), item.action.clone())).collect();
    assert_eq!(entries, vec![("Import", Some(UiAction::Gallery { action: GalleryAction::ImportFile { target: harbour.id.clone() } }))]);

    state.toggle_select_mode();
    state.select_all_visible();
    assert!(state.selected.iter().all(|id| state.drawings.iter().any(|d| &d.id == id)));
    assert!(!state.selected.contains(&harbour.id));

    state.route = GalleryRoute::Stack { name: "Work".into() };
    assert_eq!(state.visible_items().iter().map(GalleryItem::name).collect::<Vec<_>>(), ["P1", "Leaf.clip"]);
    state.route = GalleryRoute::Trash;
    assert_eq!(state.visible_items().iter().map(GalleryItem::name).collect::<Vec<_>>(), ["Old"]);

    assert!(state.import_file_prompt_view(&en).is_none());
    state.import_file_prompt = Some(harbour.id.clone());
    let prompt = state.view(caps, false, &en).import_file_prompt.expect("import sheet");
    assert_eq!(prompt.title, "Import “Harbour.psd”?");
    assert_eq!(prompt.message, "This converts the file to Capy Canvas format. The original file won’t change.");
    assert_eq!((prompt.confirm_label.as_str(), prompt.cancel_label.as_str()), ("Import", "Cancel"));
    state.importables.retain(|file| file.id != harbour.id);
    assert!(state.view(caps, false, &en).import_file_prompt.is_none());
}

#[test]
fn the_drawings_filter_hides_file_tiles_keeps_folders_and_is_saved_as_a_preference() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        listed: true,
        drawings: vec![drawing(FolderId::primary(), "A.capy", "A", None, 100), drawing(FolderId::primary(), "Work/P1.capy", "P1", Some("Work"), 90)],
        importables: vec![importable("Sky.png", None, 50), importable("Work/Leaf.png", Some("Work"), 10)],
        ..Default::default()
    };
    let names = |state: &GalleryState| state.visible_items().iter().map(|item| item.name().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(&state), ["A", "Work", "Sky.png"]);

    state.files = GalleryFiles::Drawings;
    assert_eq!(names(&state), ["A", "Work"]);
    state.route = GalleryRoute::Stack { name: "Work".into() };
    assert_eq!(names(&state), ["P1"]);
    let caps = GalleryCapabilities { show_in_files: true, share_files: true, folder_picker: true, photo_picker: false };
    let menu = state.view(caps, false, &en).files_menu(&en);
    let entries: Vec<_> = menu.sections.iter().flatten().map(|item| (item.label.as_str(), item.selected, item.action.clone())).collect();
    let show = |files| Some(UiAction::Gallery { action: GalleryAction::ShowFiles { files } });
    assert_eq!(entries, vec![("Capy drawings", Some(true), show(GalleryFiles::Drawings)), ("All images", Some(false), show(GalleryFiles::All))]);

    let mut settings = crate::Settings::default();
    assert!(!serde_json::to_string(&settings).unwrap().contains("gallery_files"));
    settings.gallery_files = GalleryFiles::Drawings;
    let saved = serde_json::to_string(&settings).unwrap();
    assert!(saved.contains(r#""gallery_files":"drawings""#), "{saved}");
    assert_eq!(crate::Settings::restore(&saved).gallery_files, GalleryFiles::Drawings);
    assert_eq!(crate::Settings::restore(&saved.replace(r#""drawings""#, r#""sketches""#)).gallery_files, GalleryFiles::All);
}

#[test]
fn a_photo_picker_turns_import_into_photos_then_files_and_other_hosts_keep_one_import() {
    let import = |action| Some(UiAction::Gallery { action });
    let entries = |items: &[ContextMenuItem]| items.iter().map(|item| (item.label.clone(), item.action.clone())).collect::<Vec<_>>();
    for &language in crate::localization::SHIPPED_LANGUAGES {
        let loc = Localizer::shared(language);
        let photos = loc.text(MessageId::GALLERY_IMPORT_FROM_PHOTOS).to_string();
        let files = loc.text(MessageId::GALLERY_IMPORT_FROM_FILES).to_string();
        let sources = vec![(photos, import(GalleryAction::ImportPhotos)), (files, import(GalleryAction::Import))];
        let mobile = GalleryView { capabilities: GalleryCapabilities { photo_picker: true, ..Default::default() }, ..GalleryView::default() };
        assert_eq!(entries(&mobile.import_menu(&loc).sections.concat()), sources, "{language:?}");
        let more = mobile.more_menu(&loc);
        let submenu = &more.sections[1][0];
        assert_eq!((submenu.label.as_str(), &submenu.action), (&*loc.text(MessageId::GALLERY_IMPORT), &None), "{language:?}");
        assert_eq!(entries(&submenu.sections.concat()), sources, "{language:?}: the phone More menu offers the same choices");
        let empty = mobile.empty_space_menu(Platform::Android, &loc).sections.concat();
        let submenu = empty.iter().find(|item| item.label == *loc.text(MessageId::GALLERY_IMPORT)).expect("the empty-space menu offers Import");
        assert_eq!((&submenu.action, entries(&submenu.sections.concat())), (&None, sources.clone()), "{language:?}: the empty-space menu offers the same choices");

        let desktop_import = (loc.text(MessageId::GALLERY_ACTION_IMPORT).to_string(), import(GalleryAction::Import));
        let desktop = GalleryView::default();
        assert_eq!(entries(&desktop.more_menu(&loc).sections[1]), vec![desktop_import.clone()], "{language:?}");
        assert!(entries(&desktop.empty_space_menu(Platform::Gtk, &loc).sections.concat()).contains(&desktop_import), "{language:?}");
    }
}

#[test]
fn a_folders_cover_and_count_follow_the_files_filter() {
    let en = Localizer::shared(UiLanguage::English);
    let mut poster = importable("Lion/Poster.psd", Some("Lion"), 300);
    poster.preview_size = Some([400, 300]);
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        listed: true,
        importables: vec![importable("Lion/Sketch.png", Some("Lion"), 200), poster.clone(), importable("Lion/Studies/Paw.png", Some("Lion/Studies"), 100)],
        ..Default::default()
    };
    state.subdirectories.push((FolderId::primary(), "Lion".into()));
    let lion = |state: &GalleryState| match state.visible_items().into_iter().next() {
        Some(GalleryItem::Stack(lion)) => lion,
        other => panic!("expected the Lion folder: {other:?}"),
    };

    let caps = GalleryCapabilities { show_in_files: true, share_files: true, folder_picker: true, photo_picker: false };
    let counts = |state: &GalleryState| state.sidebar(caps, &en).iter().map(|entry| entry.count).take(2).collect::<Vec<_>>();
    let all = lion(&state);
    assert_eq!((all.cover.as_ref().map(|thumb| &thumb.id), all.cover_size, state.files.folder_count(&all, &en).as_str()), (Some(&poster.id), Some([400, 300]), "3 items"));
    assert_eq!(counts(&state), [Some(3), Some(3)]);
    state.files = GalleryFiles::Drawings;
    let drawings = lion(&state);
    assert_eq!((drawings.cover.as_ref(), drawings.cover_size, state.files.folder_count(&drawings, &en).as_str()), (None, None, "0 drawings"));
    assert_eq!(counts(&state), [Some(0), Some(0)]);
}

#[test]
fn a_folder_stacks_its_cover_in_front_of_its_next_two_newest_pictures_under_the_files_filter() {
    let mut poster = importable("Lion/Poster.psd", Some("Lion"), 400);
    poster.preview_size = Some([400, 300]);
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        listed: true,
        drawings: vec![
            drawing(FolderId::primary(), "Lion/Studies/Mane.capy", "Mane", Some("Lion/Studies"), 500),
            drawing(FolderId::primary(), "Lion/Roar.capy", "Roar", Some("Lion"), 300),
            drawing(FolderId::primary(), "Lion/Paw.capy", "Paw", Some("Lion"), 100),
        ],
        importables: vec![importable("Lion/Sketch.png", Some("Lion"), 200), poster],
        ..Default::default()
    };
    let stack = |state: &GalleryState| match state.visible_items().into_iter().next() {
        Some(GalleryItem::Stack(lion)) => {
            let entry = |thumb: &GalleryThumb| thumb.id.entry.0.clone();
            (lion.cover.as_ref().map(entry), lion.behind.iter().map(|(reference, size)| (entry(reference), *size)).collect::<Vec<_>>())
        }
        other => panic!("expected the Lion folder: {other:?}"),
    };
    let card = |entry: &str, size| (entry.to_owned(), size);
    assert_eq!(stack(&state), (Some("Lion/Poster.psd".into()), vec![card("Lion/Studies/Mane.capy", Some([4096, 3072])), card("Lion/Roar.capy", Some([4096, 3072]))]));
    state.files = GalleryFiles::Drawings;
    assert_eq!(stack(&state), (Some("Lion/Roar.capy".into()), vec![card("Lion/Studies/Mane.capy", Some([4096, 3072])), card("Lion/Paw.capy", Some([4096, 3072]))]));
    state.drawings.truncate(2);
    assert_eq!(stack(&state), (Some("Lion/Roar.capy".into()), vec![card("Lion/Studies/Mane.capy", Some([4096, 3072]))]));
    state.drawings.truncate(1);
    state.drawings[0].stack = Some("Lion".into());
    assert_eq!(stack(&state), (Some("Lion/Studies/Mane.capy".into()), Vec::new()));
}

#[test]
fn listed_import_kind_matches_the_import_picker_by_name() {
    assert_eq!(listed_import_kind("Harbour.psd"), Some(GalleryImportFileKind::Psd));
    assert_eq!(listed_import_kind("Poster.PSB"), Some(GalleryImportFileKind::Psd));
    assert_eq!(listed_import_kind("Panel.clip"), Some(GalleryImportFileKind::Psd));
    assert_eq!(listed_import_kind("Sketch.procreate"), Some(GalleryImportFileKind::Psd));
    assert_eq!(listed_import_kind("Sky.jpeg"), Some(GalleryImportFileKind::Image));
    assert_eq!(listed_import_kind("Camera.jfif"), Some(GalleryImportFileKind::Image));
    assert_eq!(listed_import_kind("Photo.JFIF"), Some(GalleryImportFileKind::Image));
    assert_eq!(listed_import_kind("Leaf.png"), Some(GalleryImportFileKind::Image));
    for hidden in ["Drawing.capy", "notes.txt", "Pencils.brushset", "Inks.abr", "Pack.sut", "Workspace.zip", ".Leaf.png", "._Leaf.png", "Thumbs.db", "Leaf"] {
        assert_eq!(listed_import_kind(hidden), None, "{hidden}");
    }
}

fn located(kinds: &[(GalleryFolderKind, GalleryAccessState)], route: GalleryRoute) -> GalleryState {
    let folders = kinds
        .iter()
        .enumerate()
        .map(|(index, (kind, access))| GalleryFolder {
            id: if index == 0 { FolderId::primary() } else { FolderId::fallback() },
            role: if index == 0 { FolderRole::Primary } else { FolderRole::Fallback },
            kind: kind.clone(),
            access: access.clone(),
        })
        .collect();
    GalleryState { screen: ScreenMode::Gallery, route, folders, ..Default::default() }
}

fn path_labels(view: &GalleryView) -> Vec<&str> {
    view.path.iter().map(|segment| segment.label.as_str()).collect()
}

#[test]
fn gallery_path_names_where_saves_go_in_the_system_file_manager_words() {
    use GalleryAccessState::{Ready, ReadOnly, Unreachable};
    use GalleryFolderKind as K;
    let en = Localizer::shared(UiLanguage::English);
    let de = Localizer::shared(UiLanguage::German);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let documents = |name: Option<&str>| K::Documents { folder_name: name.map(str::to_owned) };
    type Row<'a> = (&'a str, Vec<(K, GalleryAccessState)>, &'a Localizer, &'a str);
    let rows: [Row<'_>; 11] = [
        ("Linux Documents", vec![(documents(Some("Dokumente")), Ready), (K::OnDevice, Ready)], &en, "Dokumente"),
        ("unreachable Documents", vec![(documents(None), Unreachable), (K::OnDevice, Ready)], &en, "App storage"),
        ("read-only Documents", vec![(documents(None), ReadOnly), (K::OnDevice, Ready)], &en, "App storage"),
        ("app-private home", vec![(K::OnDevice, Ready)], &en, "App storage"),
        ("Windows", vec![(documents(None), Ready), (K::OnDevice, Ready)], &de, "Dokumente"),
        ("macOS iCloud", vec![(K::ICloudDrive, Ready), (K::OnDevice, Ready)], &en, "iCloud Drive"),
        ("iPad local", vec![(K::OnMyIPad, Ready)], &en, "On My iPad"),
        ("iPhone local", vec![(K::OnMyIPhone, Ready)], &de, "Auf meinem iPhone"),
        ("Android Documents", vec![(documents(None), Ready)], &en, "Documents"),
        ("Web", vec![(K::Browser, Ready)], &en, "Browser storage"),
        ("no folders", vec![], &de, "App-Speicher"),
    ];
    for (row, kinds, loc, place) in rows {
        let view = located(&kinds, GalleryRoute::Root).view(caps, false, loc);
        assert_eq!(path_labels(&view), [place, "Capy Canvas"], "{row}");
        assert_eq!(view.title(), "Capy Canvas", "{row}");
        assert!(view.path.iter().all(|segment| segment.link.is_none()), "{row}: nothing at the root navigates");
    }
}

#[test]
fn gallery_path_appends_stacks_links_only_the_root_and_shows_recently_deleted_on_its_own() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let documents = vec![(GalleryFolderKind::Documents { folder_name: None }, GalleryAccessState::Ready)];
    let segment = |label: &str, link: Option<GalleryRoute>| GalleryPathSegment { label: label.into(), link };

    let mut stack = located(&documents, GalleryRoute::Stack { name: "Sketchbook".into() });
    stack.drawings.push(drawing(FolderId::primary(), "Sketchbook/A.capy", "A", Some("Sketchbook"), 10));
    let view = stack.view(caps, false, &en);
    assert_eq!(
        view.path,
        [segment("Documents", None), segment("Capy Canvas", Some(GalleryRoute::Root)), segment("Sketchbook", None)]
    );
    assert_eq!(view.title(), "Sketchbook");

    let mut trash = located(&documents, GalleryRoute::Trash);
    let mut old = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 10);
    old.deleted_ms = Some(20);
    trash.drawings.push(old);
    let trash = trash.view(caps, false, &en);
    assert_eq!(trash.path, [segment("Recently deleted", None)]);
    assert_eq!(trash.path_action(0, true), Some(GalleryPathAction::OpenFolderMenu));
    assert_eq!(trash.current_folder_menu(Platform::Gtk, &en), Some(trash.trash_context_menu(&en)));

    let web = located(&[(GalleryFolderKind::Browser, GalleryAccessState::Ready)], GalleryRoute::Stack { name: "Ideas".into() });
    assert_eq!(
        web.view(caps, false, &en).path,
        [segment("Browser storage", None), segment("Capy Canvas", Some(GalleryRoute::Root)), segment("Ideas", None)]
    );
}

#[test]
fn quick_new_uses_last_size_used_or_this_screen_and_menu_offers_recent_and_saved_sizes() {
    let en = Localizer::shared(UiLanguage::English);
    let screen = Some(crate::ScreenInfo { extent: [2560, 1440], ppi: Some(144) });

    let empty = crate::NewDocumentSettings::default();
    assert_eq!(
        empty.opening_setup(screen),
        crate::new_drawing::built_in(crate::new_drawing::SCREEN_PAD, screen).unwrap(),
        "with no history + New must use the screen pad"
    );

    let mut with_history = crate::NewDocumentSettings::default();
    let square = crate::new_drawing::built_in("square-post", screen).unwrap();
    with_history
        .apply(crate::NewDocumentAction::Created {
            setup: square.clone(),
            preset: Some(crate::PresetKey::BuiltIn("square-post".into())),
        })
        .unwrap();
    assert_eq!(
        with_history.opening_setup(screen),
        square,
        "with history + New must use the first entry in recent"
    );

    let saved_setup = crate::new_drawing::built_in("full-hd", screen).unwrap();
    with_history.setups.push(crate::SavedSetup {
        name: "My Poster".into(),
        group: crate::PresetGroup::Yours,
        setup: saved_setup,
    });

    let menu = new_drawing_menu(&with_history, screen, &[], &en);
    let actions: Vec<&UiAction> = menu
        .sections
        .iter()
        .flatten()
        .filter_map(|item| item.action.as_ref())
        .collect();
    assert!(
        actions.contains(&&UiAction::Gallery {
            action: GalleryAction::CreateQuick {
                preset: Some(crate::PresetKey::BuiltIn("square-post".into())),
            },
        }),
        "menu must include recent setup action: {actions:?}"
    );
    assert!(
        actions.contains(&&UiAction::Gallery {
            action: GalleryAction::CreateQuick {
                preset: Some(crate::PresetKey::Saved("My Poster".into())),
            },
        }),
        "menu must include saved setup action: {actions:?}"
    );
    assert!(
        !actions.contains(&&UiAction::Gallery { action: GalleryAction::CreateNew }),
        "New itself opens the New drawing dialog, so the quick menu repeats none of it: {actions:?}"
    );
    assert!(new_drawing_menu(&empty, screen, &[], &en).sections.is_empty());
}

#[test]
fn sidebar_lists_locations_nested_folders_add_folder_and_cross_location_trash() {
    let en = Localizer::shared(UiLanguage::English);
    let art_id = FolderId("added-art".into());
    let usb_id = FolderId("added-usb".into());
    let mut trashed_home = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 10);
    trashed_home.deleted_ms = Some(20);
    let mut trashed_art = drawing(art_id.clone(), ".recently-deleted/Gone.capy", "Gone", None, 15);
    trashed_art.deleted_ms = Some(30);

    let state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        active_location: None,
        folders: vec![
            GalleryFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::Documents { folder_name: None },
                access: GalleryAccessState::Ready,
            },
            GalleryFolder {
                id: art_id.clone(),
                role: FolderRole::Custom,
                kind: GalleryFolderKind::Added { label: "Art".into(), place: Some("Nextcloud".into()) },
                access: GalleryAccessState::Ready,
            },
            GalleryFolder {
                id: usb_id.clone(),
                role: FolderRole::Custom,
                kind: GalleryFolderKind::Added { label: "Old sketches".into(), place: Some("USB drive".into()) },
                access: GalleryAccessState::Unreachable,
            },
        ],
        drawings: vec![
            drawing(FolderId::primary(), "Home.capy", "Home", None, 100),
            drawing(FolderId::primary(), "Studies/One.capy", "One", Some("Studies"), 90),
            drawing(art_id.clone(), "Harbor.capy", "Harbor", None, 80),
            drawing(art_id.clone(), "Ink/Two.capy", "Two", Some("Ink"), 70),
            trashed_home,
            trashed_art,
        ],
        ..Default::default()
    };

    let desktop_caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let view = state.view(desktop_caps, false, &en);
    let labels: Vec<_> = view
        .sidebar
        .iter()
        .map(|e| (e.label.as_str(), e.subtitle.as_deref(), e.count, e.depth, e.unavailable))
        .collect();
    assert_eq!(
        labels,
        vec![
            ("Capy Canvas", Some("Documents"), Some(2), 0, false),
            ("Studies", None, Some(1), 1, false),
            ("Art", Some("Nextcloud"), Some(2), 0, false),
            ("Ink", None, Some(1), 1, false),
            ("Old sketches", Some("USB drive").and(Some("Not connected")), None, 0, true),
            ("Add folder", None, None, 0, false),
            ("Unsaved", None, Some(0), 0, false),
            ("Recently deleted", None, Some(2), 0, false),
        ]
    );

    let firefox_caps = GalleryCapabilities { show_in_files: false, share_files: false, folder_picker: false, photo_picker: false };
    let firefox_view = state.view(firefox_caps, false, &en);
    assert!(
        !firefox_view.sidebar.iter().any(|e| matches!(e.kind, GallerySidebarKind::AddFolder)),
        "Add folder must be hidden when folder_picker is unavailable"
    );

    let mut trash_state = state.clone();
    trash_state.route = GalleryRoute::Trash;
    let trash_view = trash_state.view(desktop_caps, false, &en);
    assert_eq!(trash_view.items.len(), 2, "Recently deleted aggregates across all locations");
}

#[test]
fn path_click_actions_and_context_menus_follow_platform_and_item_rules() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let no_reveal = GalleryCapabilities { show_in_files: false, share_files: true, folder_picker: true, photo_picker: false };

    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Stack { name: "Studies".into() },
        folders: vec![GalleryFolder {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None },
            access: GalleryAccessState::Ready,
        }],
        drawings: vec![
            drawing(FolderId::primary(), "Studies/One.capy", "One", Some("Studies"), 100),
            drawing(FolderId::primary(), "Studies/Two.capy", "Two", Some("Studies"), 90),
        ],
        ..Default::default()
    };

    let desktop = state.view(caps, false, &en);
    assert_eq!(desktop.path_action(0, true), None);
    assert_eq!(desktop.path_action(0, false), Some(GalleryPathAction::OpenSidebar));
    assert_eq!(
        desktop.path_action(1, true),
        Some(GalleryPathAction::Navigate { folder: None, route: GalleryRoute::Root })
    );
    assert_eq!(desktop.path_action(2, true), Some(GalleryPathAction::OpenFolderMenu));

    let tablet = state.view(no_reveal, false, &en);
    assert_eq!(tablet.path_action(0, true), Some(GalleryPathAction::OpenSidebar));

    state.route = GalleryRoute::Root;
    let root = state.view(caps, false, &en);
    assert_eq!(root.path_action(0, true), None);
    assert_eq!(root.path_action(0, false), Some(GalleryPathAction::OpenSidebar));
    assert_eq!(root.path_action(1, true), Some(GalleryPathAction::OpenFolderMenu));
    assert_eq!(root.path_action(2, true), None);

    let empty_linux = desktop.empty_space_menu(Platform::Gtk, &en);
    let empty_labels: Vec<&str> = empty_linux.sections.iter().flatten().map(|i| i.label.as_str()).collect();
    assert_eq!(empty_labels, vec!["New drawing…", "New folder", "Import…", "Show in Files"]);

    let empty_mac = desktop.empty_space_menu(Platform::Mac, &en);
    assert!(empty_mac.sections.iter().flatten().any(|i| i.label == "Show in Finder"));
    let empty_win = desktop.empty_space_menu(Platform::Windows, &en);
    assert!(empty_win.sections.iter().flatten().any(|i| i.label == "Show in Explorer"));
    let empty_web = tablet.empty_space_menu(Platform::Web, &en);
    assert!(!empty_web.sections.iter().flatten().any(|i| i.label.contains("Show in")));

    let drawing_menu = desktop.item_context_menu(0, Platform::Gtk, &en).unwrap();
    let d_labels: Vec<&str> = drawing_menu.sections.iter().flatten().map(|i| i.label.as_str()).collect();
    assert!(d_labels.contains(&"Open"));
    assert!(d_labels.contains(&"Rename"));
    assert!(d_labels.contains(&"Duplicate"));
    assert!(d_labels.contains(&"Move to folder…"));
    assert!(d_labels.contains(&"Export…"));
    assert!(d_labels.contains(&"Show in Files"));
    assert!(d_labels.contains(&"Delete"));

    let added_menu = desktop.location_context_menu("Art".into(), Some(FolderId("art".into())), true, Platform::Gtk, &en);
    assert!(added_menu.sections.iter().flatten().any(|i| i.label == "Remove from sidebar"));
    let home_menu = desktop.location_context_menu("Capy Canvas".into(), None, false, Platform::Gtk, &en);
    assert!(!home_menu.sections.iter().flatten().any(|i| i.label == "Remove from sidebar"));

    let capy_menu = crate::header::capy_icon_menu(&en);
    assert_eq!(capy_menu.sections.iter().flatten().count(), 1);

    state.select_mode = true;
    state.selected.insert(state.drawings[0].id.clone());
    state.selected.insert(state.drawings[1].id.clone());
    let multi = state.view(caps, false, &en);
    let multi_menu = multi.item_context_menu(0, Platform::Gtk, &en).unwrap();
    let m_labels: Vec<&str> = multi_menu.sections.iter().flatten().map(|i| i.label.as_str()).collect();
    assert_eq!(m_labels, vec!["Save", "Discard Changes", "Move to folder…", "Duplicate", "Export…", "Delete"]);
    assert_eq!(
        multi_menu.sections[2][0].action,
        Some(UiAction::Gallery { action: GalleryAction::DeleteSelected })
    );
}

#[test]
fn selection_context_menu_counts_folders_disables_drawing_only_items_and_uses_delete_selected() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let primary = FolderId::primary();
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        select_mode: true,
        folders: vec![GalleryFolder {
            id: primary.clone(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            access: GalleryAccessState::Ready,
        }],
        subdirectories: vec![
            (primary.clone(), "EmptyA".into()),
            (primary.clone(), "EmptyB".into()),
            (primary.clone(), "Work".into()),
        ],
        drawings: vec![
            drawing(primary.clone(), "Loose.capy", "Loose", None, 400),
            drawing(primary.clone(), "Work/One.capy", "One", Some("Work"), 300),
            drawing(primary.clone(), "Work/Two.capy", "Two", Some("Work"), 200),
        ],
        ..Default::default()
    };

    fn labels(m: &ContextMenu) -> Vec<(&str, bool)> { m.sections.iter().flatten().map(|i| (i.label.as_str(), i.enabled)).collect() }
    assert!(state.view(caps, false, &en).selection_context_menu(Platform::Gtk, &en).is_none());
    state.selected_folders.insert("Work".into());
    let one_folder = state.view(caps, false, &en);
    assert_eq!((one_folder.selected_count, one_folder.selected.len()), (1, 2));
    let work_idx = one_folder.items.iter().position(|item| item.name() == "Work").unwrap();
    let folder_menu = one_folder.item_context_menu(work_idx, Platform::Gtk, &en).unwrap();
    assert_eq!(labels(&folder_menu), vec![("Open", true), ("Rename", true), ("Show in Files", true), ("Move to folder…", true), ("Duplicate", true), ("Export…", false), ("Delete", true)]);
    state.select_mode = false;
    let plain_menu = state.view(caps, false, &en).item_context_menu(work_idx, Platform::Gtk, &en).unwrap();
    assert_eq!(labels(&plain_menu), vec![("Open", true), ("Rename", true), ("Show in Files", true), ("Delete", true)]);
    state.select_mode = true;
    state.clear_selection();
    state.selected_folders.insert("EmptyA".into());
    state.selected_folders.insert("EmptyB".into());
    let empty_folders = state.view(caps, false, &en);
    assert_eq!((empty_folders.selected_count, empty_folders.selected.is_empty()), (2, true));
    let empty_menu = empty_folders.item_context_menu(0, Platform::Gtk, &en).unwrap();
    assert_eq!(labels(&empty_menu), vec![("Save", false), ("Discard Changes", false), ("Move to folder…", true), ("Duplicate", true), ("Export…", false), ("Delete", true)]);
    assert_eq!((&empty_menu.sections[1][1].action, &empty_menu.sections[1][2].action, &empty_menu.sections[2][0].action), (&Some(UiAction::Gallery { action: GalleryAction::DuplicateSelected }), &Some(UiAction::Gallery { action: GalleryAction::ShareSelected }), &Some(UiAction::Gallery { action: GalleryAction::DeleteSelected })));
    assert_eq!(empty_menu.sections[1][0].sections[0].iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), vec!["Work"]);
    state.clear_selection();
    state.selected_folders.insert("EmptyA".into());
    state.selected.insert(state.drawings[0].id.clone());
    assert_eq!(labels(&state.view(caps, false, &en).item_context_menu(0, Platform::Gtk, &en).unwrap()), vec![("Save", false), ("Discard Changes", false), ("Move to folder…", true), ("Duplicate", true), ("Export…", true), ("Delete", true)]);
    state.selected_folders.insert("Work".into());
    let share_caps = GalleryCapabilities { share_files: true, ..caps };
    assert!(!state.view(caps, false, &en).selection_context_menu(Platform::Gtk, &en).unwrap().sections[1][2].enabled);
    assert!(state.view(share_caps, false, &en).selection_context_menu(Platform::Gtk, &en).unwrap().sections[1][2].enabled);
    let pending_id = GalleryRef::pending(primary.clone(), DrawingKey::new(7).unwrap());
    state.clear_selection();
    state.pending_drawings.push(GalleryDrawing { id: pending_id.clone(), on_this_device: true, ..drawing(primary.clone(), ".pending-7", "Draft", None, 500) });
    state.selected.insert(pending_id);
    let pending_actions = state.selection_actions(share_caps, &en);
    assert!(pending_actions.iter().any(|a| a.kind == GalleryBulkActionKind::Share && !a.enabled));
    assert!(pending_actions.iter().any(|a| a.kind == GalleryBulkActionKind::Duplicate && !a.enabled));
    assert!(!pending_actions.iter().any(|a| a.kind == GalleryBulkActionKind::MoveToPrimary));
    state.selected.insert(state.drawings[0].id.clone());
    assert!(state.selection_actions(caps, &en).iter().any(|a| a.kind == GalleryBulkActionKind::Share && !a.enabled));
    state.clear_selection();
    state.subdirectories.extend([
        "Tall", "Tall/Mid", "Tall/Mid/Leaf", "D1/D2/D3/D4/D5", "D1/D2/D3/D4/D5/D6",
        "D1/D2/D3/D4/D5/Tall", "D1/D2/D3/D4/D5/Tall/Mid", "D1/D2/D3/D4/D5/Tall/Mid/Leaf",
    ].into_iter().map(|s| (primary.clone(), s.into())));
    state.selected_folders.insert("Tall".into());
    state.selected.insert(state.drawings[0].id.clone());
    let sub = state.view(share_caps, false, &en).selection_context_menu(Platform::Gtk, &en).unwrap().sections[1][0].sections.clone();
    assert!(sub.len() == 2 && sub[0].iter().any(|i| i.label == "D1 / D2 / D3 / D4 / D5") && !sub[0].iter().any(|i| i.label.contains("D6") || i.label.starts_with("Tall")));
    state.route = GalleryRoute::Stack { name: "D1/D2/D3/D4/D5".into() };
    state.clear_selection();
    state.selected_folders.insert("D1/D2/D3/D4/D5/Tall".into());
    state.selected.insert(state.drawings[0].id.clone());
    assert_eq!(state.view(share_caps, false, &en).selection_context_menu(Platform::Gtk, &en).unwrap().sections[1][0].sections.len(), 1);
    state.route = GalleryRoute::Root;
    state.clear_selection();
    state.subdirectories.push((primary.clone(), "Max/2/3/4/5/6/7/8".into()));
    state.selected_folders.insert("Max".into());
    state.selected.insert(state.drawings[0].id.clone());
    assert!(state.selection_actions(share_caps, &en).iter().any(|a| a.kind == GalleryBulkActionKind::Stack && !a.enabled));
    state.select_mode = false;
    state.clear_selection();
    state.route = GalleryRoute::Stack { name: "Max/2/3/4/5/6/7/8".into() };
    state.drawings.push(drawing(primary.clone(), "Max/2/3/4/5/6/7/8/Deep.capy", "Deep", Some("Max/2/3/4/5/6/7/8"), 600));
    assert_eq!(state.view(share_caps, false, &en).item_context_menu(0, Platform::Gtk, &en).unwrap().sections[1][2].sections.len(), 1);
    state.route = GalleryRoute::Root;
    let moved_from = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Work/One.capy").unwrap() };
    let moved_to = GalleryRef { folder: primary, entry: GalleryEntryId::new("EmptyA/Work/One.capy").unwrap() };
    state.order.insert("/".into(), vec!["/Work".into(), "/EmptyA".into()]);
    state.order.insert("/Work".into(), vec![GalleryItemKey::Drawing { target: moved_from.clone() }.order_key()]);
    assert!(state.remap_order(&[(moved_from, moved_to.clone())], None, &[("Work".into(), "EmptyA/Work".into())]));
    assert_eq!((state.order.get("/"), state.order.get("/Work"), state.order.get("/EmptyA/Work")), (Some(&vec!["/EmptyA".into()]), None, Some(&vec![GalleryItemKey::Drawing { target: moved_to }.order_key()])));
}

#[test]
fn folder_roots_skips_save_root_when_case_variant_exists() {
    let (primary, fallback) = (FolderId::primary(), FolderId::fallback());
    let mut state = GalleryState {
        folders: vec![
            GalleryFolder { id: primary.clone(), role: FolderRole::Primary, kind: GalleryFolderKind::Documents { folder_name: None }, access: GalleryAccessState::Ready },
            GalleryFolder { id: fallback.clone(), role: FolderRole::Fallback, kind: GalleryFolderKind::OnDevice, access: GalleryAccessState::Ready },
        ],
        subdirectories: vec![(fallback.clone(), "Studies".into())],
        ..Default::default()
    };
    assert_eq!(state.folder_roots("Studies"), vec![fallback.clone(), primary.clone()]);
    state.subdirectories.push((primary, "studies".into()));
    assert_eq!(state.folder_roots("Studies"), vec![fallback]);
}

#[test]
fn new_folder_is_made_inside_the_shown_folder() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let art = FolderId("art".into());
    let folder = |id: FolderId, role| GalleryFolder { id, role, kind: GalleryFolderKind::OnDevice, access: GalleryAccessState::Ready };
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        active_location: Some(art.clone()),
        route: GalleryRoute::Stack { name: "Studies".into() },
        folders: vec![folder(FolderId::primary(), FolderRole::Primary), folder(art.clone(), FolderRole::Custom)],
        drawings: vec![drawing(art.clone(), "Studies/One.capy", "One", Some("Studies"), 100)],
        ..Default::default()
    };
    let actions = |menu: &ContextMenu| -> Vec<GalleryAction> {
        menu.sections.iter().flatten().filter_map(|item| match &item.action {
            Some(UiAction::Gallery { action }) => Some(action.clone()),
            _ => None,
        }).collect()
    };
    let creates_or_removes = |menu: &ContextMenu| actions(menu).iter()
        .any(|action| matches!(action, GalleryAction::CreateFolder { .. } | GalleryAction::RemoveAddedFolder { .. }));

    let inside = state.view(caps, false, &en);
    let create_inside = GalleryAction::CreateFolder { folder: Some(art.clone()), name: None, parent: Some("Studies".into()) };
    for platform in [Platform::Web, Platform::Gtk] {
        assert!(actions(&inside.empty_space_menu(platform, &en)).contains(&create_inside), "{platform:?}");
    }
    let folder_menu = inside.current_folder_menu(Platform::Gtk, &en).unwrap();
    assert_eq!(actions(&folder_menu), vec![create_inside.clone(), GalleryAction::RevealStack { name: "Studies".into() }]);
    assert_eq!(folder_menu.title, "Studies");
    let without_files = state.view(GalleryCapabilities { show_in_files: false, ..caps }, false, &en);
    assert_eq!(actions(&without_files.current_folder_menu(Platform::Web, &en).unwrap()), vec![create_inside]);
    assert!(!creates_or_removes(&inside.item_context_menu(0, Platform::Gtk, &en).unwrap()));

    state.route = GalleryRoute::Root;
    let root = state.view(caps, false, &en);
    let create_here = GalleryAction::CreateFolder { folder: Some(art.clone()), name: None, parent: None };
    assert!(actions(&root.empty_space_menu(Platform::Web, &en)).contains(&create_here));
    let location_menu = actions(&root.current_folder_menu(Platform::Gtk, &en).unwrap());
    assert!(location_menu.contains(&create_here) && location_menu.contains(&GalleryAction::RemoveAddedFolder { folder: art }));
}

#[test]
fn saved_added_folders_settings_ignore_unknown_fields_and_drop_unreadable_entries() {
    let raw = r#"{
        "version": 1,
        "gallery_sidebar_hidden": true,
        "gallery_added_folders": [
            {"id": "art", "label": "Art", "place": "Nextcloud", "token": "/home/painter/Nextcloud/Art", "future_flag": 42},
            {"id": "bad/slash", "label": "Bad", "token": "x"},
            {"id": "missing_token", "label": "Broken"},
            "not-an-object",
            {"id": "usb", "label": "Old sketches", "token": "bookmark-data"}
        ]
    }"#;
    let parsed: crate::Settings = serde_json::from_str(raw).expect("lenient settings parse");
    assert!(parsed.gallery_sidebar_hidden);
    assert_eq!(parsed.gallery_added_folders.len(), 2);
    assert_eq!(parsed.gallery_added_folders[0].id, FolderId("art".into()));
    assert_eq!(parsed.gallery_added_folders[0].label, "Art");
    assert_eq!(parsed.gallery_added_folders[0].place.as_deref(), Some("Nextcloud"));
    assert_eq!(parsed.gallery_added_folders[1].id, FolderId("usb".into()));
    assert_eq!(parsed.gallery_added_folders[1].place, None);

    let legacy: crate::Settings = serde_json::from_str(r#"{"version": 1}"#).expect("legacy settings");
    assert!(!legacy.gallery_sidebar_hidden);
    assert!(legacy.gallery_added_folders.is_empty());
}

#[test]
fn an_added_folder_with_no_known_place_is_on_this_device_not_in_app_storage() {
    for &language in crate::localization::SHIPPED_LANGUAGES {
        let loc = Localizer::shared(language);
        let app_storage = loc.text(MessageId::GALLERY_FOLDER_ON_DEVICE).to_string();
        let this_device = loc.text(MessageId::GALLERY_FOLDER_THIS_DEVICE).to_string();
        assert_ne!(app_storage, this_device, "{language:?}");
        for place in [None, Some(String::new()), Some("  ".to_owned())] {
            let added = GalleryFolderKind::Added { label: "Comics".into(), place };
            assert_eq!(added.place_subtitle(&loc), this_device, "{language:?}");
        }
        let nextcloud = GalleryFolderKind::Added { label: "Art".into(), place: Some("Nextcloud".into()) };
        assert_eq!(nextcloud.place_subtitle(&loc), "Nextcloud");
        assert_eq!(GalleryFolderKind::OnDevice.place_subtitle(&loc), app_storage, "{language:?}: the app's own location");
    }
    let english = Localizer::shared(UiLanguage::English);
    assert_eq!(GalleryFolderKind::Added { label: "Comics".into(), place: None }.place_subtitle(&english), "On this device");
    assert_eq!(GalleryFolderKind::OnDevice.place_subtitle(&english), "App storage");
}

#[test]
fn default_sidebar_subtitle_describes_the_current_save_destination() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = GalleryState {
        folders: vec![
            GalleryFolder { id: FolderId::primary(), role: FolderRole::Primary, kind: GalleryFolderKind::ICloudDrive, access: GalleryAccessState::Ready },
            GalleryFolder { id: FolderId::fallback(), role: FolderRole::Fallback, kind: GalleryFolderKind::OnMyIPad, access: GalleryAccessState::Ready },
        ],
        ..Default::default()
    };
    let row = |state: &GalleryState| state.sidebar(GalleryCapabilities::default(), &en).remove(0);
    assert_eq!(row(&state).subtitle.as_deref(), Some("iCloud Drive"));
    state.folders[0].access = GalleryAccessState::Unreachable;
    assert_eq!(row(&state).subtitle.as_deref(), Some("On My iPad"));
    state.folders[1].kind = GalleryFolderKind::Documents { folder_name: None };
    assert_eq!(row(&state).subtitle.as_deref(), Some("Documents"));
    state.folders[1].kind = GalleryFolderKind::OnDevice;
    assert_eq!(row(&state).subtitle.as_deref(), Some("On-device app storage"));

    state.folders.truncate(1);
    state.folders[0].access = GalleryAccessState::Ready;
    for (kind, subtitle) in [
        (GalleryFolderKind::OnMyIPhone, "On My iPhone"),
        (GalleryFolderKind::Browser, "In this browser"),
        (GalleryFolderKind::LocalDocuments, "Documents on this device"),
        (GalleryFolderKind::Documents { folder_name: Some("Dossiers".into()) }, "Dossiers"),
    ] {
        state.folders[0].kind = kind;
        let entry = row(&state);
        assert_eq!(entry.label, "Capy Canvas");
        assert_eq!(entry.subtitle.as_deref(), Some(subtitle));
    }
}

#[test]
fn a_missing_or_unreadable_gallery_sidebar_width_reads_as_the_default_without_rewriting_the_file() {
    use crate::gallery::{SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH, sidebar_width};
    let cases = [
        (r#"{"version": 1, "gallery_sidebar_hidden": true}"#, SIDEBAR_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": "wide"}"#, SIDEBAR_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": {"px": 300}}"#, SIDEBAR_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": null}"#, SIDEBAR_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": 12}"#, SIDEBAR_MIN_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": 1e9}"#, SIDEBAR_MAX_WIDTH),
        (r#"{"version": 1, "gallery_sidebar_hidden": true, "gallery_sidebar_width": 320}"#, 320.0),
    ];
    for (saved, width) in cases {
        let restored = crate::Settings::restore(saved);
        assert!(restored.gallery_sidebar_hidden, "{saved}: the other gallery setting survives");
        assert_eq!(sidebar_width(restored.gallery_sidebar_width), width, "{saved}");
    }
    let fresh = serde_json::to_value(crate::Settings::default()).unwrap();
    assert!(fresh.get("gallery_sidebar_width").is_none(), "a new install saves no width until the painter drags the edge");
}

#[test]
fn gallery_import_batch_grouping_counts_show_all_and_system_file_skipping() {
    let en = Localizer::shared(UiLanguage::English);
    let make_ref = |name: &str| GalleryRef {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new(name).unwrap(),
    };

    assert!(is_system_import_file(".DS_Store"));
    assert!(is_system_import_file("/tmp/folder/.DS_Store"));
    assert!(is_system_import_file("Thumbs.db"));
    assert!(is_system_import_file("._Poster.psd"));
    assert!(is_system_import_file("sub\\._Layer.psb"));
    assert!(!is_system_import_file("Poster.psd"));
    assert!(!is_system_import_file("Poster.psb"));
    assert!(!is_system_import_file("notes.txt"));

    assert_eq!(classify_import_file_kind("art.psd", b""), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("big.PSB", b""), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("comic.clip", b""), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("comic.CLIP", b""), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("Sketch.procreate", b""), GalleryImportFileKind::Psd);
    let krita = layer_psd::procreate::test_support::stored_zip(&[("mimetype".into(), b"application/x-krita".to_vec())]);
    let plain = layer_psd::procreate::test_support::stored_zip(&[("notes.txt".into(), b"hello".to_vec())]);
    assert_eq!(classify_import_file_kind("Painting", &krita), GalleryImportFileKind::Capy);
    assert_eq!(classify_import_file_kind("Notes", &plain), GalleryImportFileKind::Capy);
    assert_eq!(classify_import_file_kind("sketch.capy", b""), GalleryImportFileKind::Capy);
    assert_eq!(classify_import_file_kind("photo.png", b""), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("mystery", b"8BPS\x00\x01"), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("mystery", b"CSFCHUNK\x00\x00"), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("brushes.abr", b"8BPS\x00\x01"), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("brushes.sut", b"CSFCHUNK\x00\x00"), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("brushes.clip", b"SQLite format 3\0"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("future.png", b"8BPS\x00\x09"), GalleryImportFileKind::Psd);
    assert_eq!(classify_import_file_kind("brushes.abr", b"\x00\x06\x00\x018BIMsamp"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("notes.txt", b"hello"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("camera.jfif", b""), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("photo.dib", b"\x28\x00\x00\x00\x02\x00\x00\x00\x02\x00\x00\x00"), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("notdib.bin", b"\x28\x00\x00\x00\x02\x00\x00\x00\x02\x00\x00\x00"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("movie.mp4", b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("clip.mov", b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00qt  "), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("audio.wav", b"RIFF\x24\x00\x00\x00WAVEfmt "), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("next.jxl", b"\xFF\x0A\x00\x00\x00\x00\x00\x00"), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("notes.txt", b"BMO notes for sketch"), GalleryImportFileKind::Unsupported);
    assert_eq!(classify_import_file_kind("pic.bin", b"\x00\x00\x00\x18ftypmiaf\x00\x00\x00\x00miafavif"), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("pic.bin", b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic"), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("pic.bin", b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0"), GalleryImportFileKind::Image);
    assert_eq!(classify_import_file_kind("raw.abr", b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01"), GalleryImportFileKind::Image);

    let result = GalleryImportBatchResult {
        files: vec![
            GalleryImportFileOutcome::ImportedWithChanges {
                target: make_ref("A.capy"),
                name: "A".into(),
                summary: "Knockout".into(),
                has_notes: true,
            },
            GalleryImportFileOutcome::ImportedWithChanges {
                target: make_ref("B.capy"),
                name: "B".into(),
                summary: "Blend If".into(),
                has_notes: true,
            },
            GalleryImportFileOutcome::ImportedWithChanges {
                target: make_ref("C.capy"),
                name: "C".into(),
                summary: "Layer styles".into(),
                has_notes: true,
            },
            GalleryImportFileOutcome::ImportedWithChanges {
                target: make_ref("D.capy"),
                name: "D".into(),
                summary: "Text as pixels".into(),
                has_notes: true,
            },
            GalleryImportFileOutcome::ImportedClean {
                target: make_ref("Clean1.capy"),
                name: "Clean 1".into(),
            },
            GalleryImportFileOutcome::ImportedClean {
                target: make_ref("Clean2.capy"),
                name: "Clean 2".into(),
            },
            GalleryImportFileOutcome::Failed {
                file_name: "cmyk.psd".into(),
                reason: "Unsupported color profile".into(),
            },
            GalleryImportFileOutcome::Failed {
                file_name: "old.psd".into(),
                reason: "The file is damaged".into(),
            },
            GalleryImportFileOutcome::Cancelled {
                file_name: "late.psd".into(),
            },
            GalleryImportFileOutcome::Unsupported {
                file_name: "notes.txt".into(),
            },
        ],
        cancelled: true,
    };

    assert_eq!(result.imported_count(), 6);
    assert_eq!(result.total_files(), 10);

    let mut summary = GalleryImportSummaryState::new(result);
    let view = summary.view(&en);
    assert_eq!(view.title, "Imported 6 drawings");
    assert_eq!(view.subtitle, "From 10 files");
    assert_eq!(view.groups.iter().map(|g| g.count).sum::<usize>(), 10);

    let with_changes = view.groups.iter().find(|g| g.kind == GalleryImportGroupKind::WithChanges).unwrap();
    assert!(with_changes.warning);
    assert!(with_changes.expanded);
    assert_eq!(with_changes.count, 4);
    assert_eq!(with_changes.items.len(), GALLERY_IMPORT_SUMMARY_COLLAPSED_LIMIT);
    assert_eq!(with_changes.show_all_label.as_deref(), Some("Show All 4"));
    assert!(with_changes.items.iter().all(|i| i.target.is_some() && i.open_report));

    let clean = view.groups.iter().find(|g| g.kind == GalleryImportGroupKind::WithAllLayers).unwrap();
    assert!(!clean.warning);
    assert!(!clean.expanded);
    assert_eq!(clean.count, 2);
    assert!(clean.items.iter().all(|i| i.target.is_some() && !i.open_report));

    let failed = view.groups.iter().find(|g| g.kind == GalleryImportGroupKind::CouldNotImport).unwrap();
    assert!(failed.expanded);
    assert_eq!(failed.count, 3);
    assert!(failed.items.iter().all(|i| i.target.is_none() && !i.open_report));
    assert_eq!(failed.items[0].detail, "Unsupported color profile");
    assert_eq!(failed.items[1].detail, "The file is damaged");
    assert!(!failed.items[2].detail.is_empty());

    let unsupported = view.groups.iter().find(|g| g.kind == GalleryImportGroupKind::NotDrawingsOrImages).unwrap();
    assert!(!unsupported.expanded);
    assert_eq!(unsupported.count, 1);
    assert!(unsupported.items.iter().all(|i| i.target.is_none()));

    summary.show_all_group(GalleryImportGroupKind::WithChanges);
    let expanded = summary.view(&en);
    let with_changes = expanded.groups.iter().find(|g| g.kind == GalleryImportGroupKind::WithChanges).unwrap();
    assert_eq!(with_changes.items.len(), 4);
    assert!(with_changes.show_all_label.is_none());

    summary.toggle_group(GalleryImportGroupKind::WithAllLayers);
    assert!(
        summary
            .view(&en)
            .groups
            .iter()
            .find(|g| g.kind == GalleryImportGroupKind::WithAllLayers)
            .unwrap()
            .expanded
    );
}

#[test]
fn seen_import_reports_is_lenient_deduplicates_and_enforces_cap() {
    assert_eq!(SeenImportReports::parse_lenient(b"not json"), SeenImportReports::default());
    assert_eq!(SeenImportReports::parse_lenient(b"{}"), SeenImportReports::default());
    let mixed = br#"{"seen":["doc-1","",123,null,"bad\nid","doc-1","doc-2"],"future_field":true}"#;
    let parsed = SeenImportReports::parse_lenient(mixed);
    assert_eq!(parsed.seen, vec!["doc-1".to_string(), "doc-2".to_string()]);
    assert!(parsed.contains("doc-1"));
    assert!(!parsed.contains("missing"));

    let mut store = parsed;
    assert!(!store.mark_seen("doc-1"));
    assert!(store.mark_seen("doc-3"));
    let roundtrip = SeenImportReports::parse_lenient(&store.to_bytes().unwrap());
    assert_eq!(roundtrip, store);

    let mut capped = SeenImportReports::default();
    for i in 0..(MAX_SEEN_IMPORT_REPORTS + 5) {
        assert!(capped.mark_seen(format!("doc-{i}")));
    }
    assert_eq!(capped.seen.len(), MAX_SEEN_IMPORT_REPORTS);
    assert!(!capped.contains("doc-0"));
    assert!(capped.contains(&format!("doc-{}", MAX_SEEN_IMPORT_REPORTS + 4)));
}

#[test]
fn seen_import_reports_stays_within_read_cap_at_entry_limit_and_reloads_intact() {
    use std::io::Read;

    let mut store = SeenImportReports::default();
    let mut ids = Vec::with_capacity(MAX_SEEN_IMPORT_REPORTS);
    for _ in 0..MAX_SEEN_IMPORT_REPORTS {
        let id = layer_core::PortableId::random().to_string();
        assert!(store.mark_seen(id.clone()));
        ids.push(id);
    }
    assert_eq!(store.seen.len(), MAX_SEEN_IMPORT_REPORTS);

    let encoded = store.to_bytes().unwrap();
    assert!(
        encoded.len() as u64 <= MAX_SEEN_IMPORT_REPORTS_BYTES,
        "persisted store ({} bytes) must never exceed read cap ({} bytes)",
        encoded.len(),
        MAX_SEEN_IMPORT_REPORTS_BYTES
    );
    let mut limited_bytes = Vec::new();
    std::io::Cursor::new(&encoded)
        .take(MAX_SEEN_IMPORT_REPORTS_BYTES)
        .read_to_end(&mut limited_bytes)
        .unwrap();
    let reloaded = SeenImportReports::parse_lenient(&limited_bytes);
    assert_eq!(reloaded.seen.len(), MAX_SEEN_IMPORT_REPORTS);
    assert_eq!(reloaded, store);
    assert!(reloaded.contains(&ids[0]));
    assert!(reloaded.contains(ids.last().unwrap()));

    let extra = layer_core::PortableId::random().to_string();
    assert!(store.mark_seen(extra.clone()));
    assert_eq!(store.seen.len(), MAX_SEEN_IMPORT_REPORTS);
    assert!(!store.contains(&ids[0]));
    assert!(store.contains(&extra));

    let mut overfilled = SeenImportReports::default();
    for i in 0..(MAX_SEEN_IMPORT_REPORTS * 2) {
        overfilled.seen.push(format!("01234567-89ab-cdef-0123-{i:012}"));
    }
    let bounded = overfilled.to_bytes().unwrap();
    assert!(bounded.len() as u64 <= MAX_SEEN_IMPORT_REPORTS_BYTES);
    let parsed_bounded = SeenImportReports::parse_lenient(&bounded);
    assert_eq!(parsed_bounded.seen.len(), MAX_SEEN_IMPORT_REPORTS);
    assert!(parsed_bounded.contains(&format!(
        "01234567-89ab-cdef-0123-{:012}",
        MAX_SEEN_IMPORT_REPORTS * 2 - 1
    )));
}

#[test]
fn psd_first_save_notice_raises_export_psd_action_with_new_suggested_name() {
    let mut s = crate::session::test_support::session(Platform::Gtk);
    s.raise_psd_first_save_notice("Drawings".into(), "Poster 2.psd".into());
    let notice = s.state().notice.as_ref().expect("first save notice").clone();
    assert!(notice.text.contains("Drawings"));
    assert!(notice.text.contains("PSD"));
    let export_action = notice
        .actions
        .iter()
        .find(|a| a.id == crate::NoticeActionId::ExportPsd)
        .expect("Export PSD action");
    assert_eq!(export_action.label, "Export PSD…");

    let _ = s
        .dispatch(crate::UiAction::Notice {
            id: notice.id,
            accept: true,
            action: Some(crate::NoticeActionId::ExportPsd),
        })
        .unwrap();
    let req = s
        .state()
        .requests
        .iter()
        .find_map(|r| match s.document_request(r.id).ok()? {
            crate::DocumentRequest::Export { name, initial_format, .. } => Some((name.clone(), *initial_format)),
            _ => None,
        })
        .expect("export request from Export PSD notice action");
    assert_eq!(req, ("Poster 2.psd".to_string(), Some(crate::ExportFormat::Psd)));
}

#[test]
fn a_manual_order_places_moved_tiles_keeps_new_drawings_first_and_follows_renames() {
    let primary = FolderId::primary();
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        folders: vec![GalleryFolder {
            id: primary.clone(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            access: GalleryAccessState::Ready,
        }],
        drawings: vec![
            drawing(primary.clone(), "A.capy", "A", None, 400),
            drawing(primary.clone(), "B.capy", "B", None, 300),
            drawing(primary.clone(), "C.capy", "C", None, 200),
            drawing(primary.clone(), "Work/P.capy", "P", Some("Work"), 100),
        ],
        ..Default::default()
    };
    let names = |state: &GalleryState| state.visible_items().iter().map(|item| item.name().to_owned()).collect::<Vec<_>>();
    let key = |path: &str| GalleryItemKey::Drawing { target: GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new(path).unwrap() } };
    let work = GalleryItemKey::Folder { name: "Work".into() };
    assert_eq!(names(&state), ["A", "B", "C", "Work"]);

    assert!(state.reorder(&[key("A.capy")], Some(&work)));
    assert_eq!(names(&state), ["B", "C", "A", "Work"]);
    assert!(!state.reorder(&[key("A.capy")], Some(&work)), "dropping where it already is changes nothing");
    assert!(state.reorder(&[work.clone(), key("B.capy")], None));
    assert_eq!(names(&state), ["C", "A", "B", "Work"]);

    state.drawings.push(drawing(primary.clone(), "New.capy", "New", None, 500));
    assert_eq!(names(&state), ["New", "C", "A", "B", "Work"], "drawings the order has not seen yet come first");

    let a = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("A.capy").unwrap() };
    let renamed = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Apple.capy").unwrap() };
    assert!(state.remap_order(&[(a, renamed.clone())], None, &[]));
    state.drawings[0] = drawing(primary.clone(), "Apple.capy", "Apple", None, 400);
    assert_eq!(names(&state), ["New", "C", "Apple", "B", "Work"]);

    state.route = GalleryRoute::Stack { name: "Work".into() };
    state.drawings.push(drawing(primary.clone(), "Work/Q.capy", "Q", Some("Work"), 50));
    assert!(state.reorder(&[key("Work/P.capy")], None));
    assert_eq!(names(&state), ["Q", "P"]);
    assert!(state.remap_order(&[], None, &[("Work".into(), "Jobs".into())]));
    assert!(state.order.contains_key("/Jobs") && !state.order.contains_key("/Work"));
    assert!(state.order["/"].contains(&"/Jobs".to_owned()));

    let saved: crate::Settings =
        serde_json::from_value(serde_json::json!({"gallery_order": {"/": ["primary/A.capy", "/Work"], "broken": 5}})).unwrap();
    assert_eq!(saved.gallery_order.len(), 1, "an order that can't be read is dropped");
    assert_eq!(saved.gallery_order["/"], ["primary/A.capy", "/Work"]);
}

#[test]
fn selected_folders_count_as_tiles_offer_ungroup_and_ungrouping_keeps_the_folders_place() {
    let en = Localizer::shared(UiLanguage::English);
    let primary = FolderId::primary();
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        folders: vec![GalleryFolder {
            id: primary.clone(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            access: GalleryAccessState::Ready,
        }],
        drawings: vec![
            drawing(primary.clone(), "A.capy", "A", None, 400),
            drawing(primary.clone(), "Work/P.capy", "P", Some("Work"), 300),
            drawing(primary.clone(), "Work/Q.capy", "Q", Some("Work"), 200),
            drawing(primary.clone(), "B.capy", "B", None, 100),
        ],
        ..Default::default()
    };
    let names = |state: &GalleryState| state.visible_items().iter().map(|item| item.name().to_owned()).collect::<Vec<_>>();
    let caps = GalleryCapabilities::default();
    assert_eq!(names(&state), ["A", "Work", "B"]);

    state.start_selecting(GalleryItemKey::Folder { name: "Work".into() });
    let view = state.view(caps, false, &en);
    assert!(view.select_mode);
    assert_eq!(view.selected_folders, BTreeSet::from(["Work".to_owned()]));
    assert_eq!(view.selected_count, 1, "a folder counts as one selected tile");
    assert_eq!(view.selected.len(), 2, "bulk actions act on the folder's drawings");
    assert!(view.bulk_actions.iter().any(|a| a.kind == GalleryBulkActionKind::Ungroup && a.label == "Ungroup"));
    assert!(view.bulk_overflow_menu(false, &en).sections[1].iter().any(|item| item.label == "Ungroup"));

    state.route = GalleryRoute::Stack { name: "Work".into() };
    assert_eq!(names(&state), ["P", "Q"]);
    let p = GalleryItemKey::Drawing { target: GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new("Work/P.capy").unwrap() } };
    assert!(state.reorder(&[p], None));
    assert_eq!(names(&state), ["Q", "P"]);
    assert!(!state.ungroup_order("Work"), "ungrouping happens from the folder's parent");
    state.route = GalleryRoute::Root;

    assert!(state.ungroup_order("Work"));
    for (entry, name) in [("P.capy", "P"), ("Q.capy", "Q")] {
        let index = state.drawings.iter().position(|d| d.name == name).unwrap();
        let old = state.drawings[index].id.clone();
        let new = GalleryRef { folder: primary.clone(), entry: GalleryEntryId::new(entry).unwrap() };
        state.remap_order(&[(old, new)], None, &[]);
        state.drawings[index] = drawing(primary.clone(), entry, name, None, state.drawings[index].modified_ms);
    }
    state.prune_selection();
    assert_eq!(names(&state), ["A", "Q", "P", "B"], "the folder's drawings take its place in its own order");
    assert!(state.selected_folders.is_empty(), "a folder that is gone leaves the selection");
    assert!(!state.order.keys().any(|scope| scope.ends_with("Work")), "the gone folder's order is dropped");
}

#[test]
fn nested_folders_show_drawings_and_direct_subfolders_with_subtree_counts_and_leave_to_the_parent() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: false };
    let home = FolderId::primary();
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        folders: vec![GalleryFolder {
            id: home.clone(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            access: GalleryAccessState::Ready,
        }],
        subdirectories: ["Studies", "Studies/Faces", "Studies/Faces/Eyes", "Studies/Empty"]
            .into_iter()
            .map(|path| (home.clone(), path.to_owned()))
            .collect(),
        drawings: vec![
            drawing(home.clone(), "Studies/Sky.capy", "Sky", Some("Studies"), 300),
            drawing(home.clone(), "Studies/Faces/Nose.capy", "Nose", Some("Studies/Faces"), 200),
            drawing(home.clone(), "Studies/Faces/Eyes/Iris.capy", "Iris", Some("Studies/Faces/Eyes"), 100),
        ],
        ..Default::default()
    };
    let shown = |state: &GalleryState| -> Vec<(String, usize, Option<String>)> {
        let mut items: Vec<_> = state
            .view(caps, false, &en)
            .items
            .iter()
            .map(|item| match item {
                GalleryItem::Stack(stack) => (
                    stack.path.clone(),
                    stack.count,
                    stack.cover.as_ref().map(|cover| cover.id.entry.0.clone()),
                ),
                other => (other.name().to_owned(), 1, None),
            })
            .collect();
        items.sort();
        items
    };
    let tile = |path: &str, count, cover: Option<&str>| (path.to_owned(), count, cover.map(str::to_owned));

    assert_eq!(shown(&state), vec![tile("Studies", 3, Some("Studies/Sky.capy"))]);
    state.route = GalleryRoute::Stack { name: "Studies".into() };
    assert_eq!(
        shown(&state),
        vec![
            tile("Sky", 1, None),
            tile("Studies/Empty", 0, None),
            tile("Studies/Faces", 2, Some("Studies/Faces/Nose.capy")),
        ]
    );
    state.drawings.retain(|d| d.name != "Nose");
    assert_eq!(shown(&state)[2], tile("Studies/Faces", 1, Some("Studies/Faces/Eyes/Iris.capy")));

    state.route = GalleryRoute::Stack { name: "Studies/Faces/Eyes".into() };
    let view = state.view(caps, false, &en);
    let crumbs: Vec<_> = view.path.iter().rev().take(4).rev().map(|segment| (segment.label.as_str(), segment.link.clone())).collect();
    assert_eq!(
        crumbs,
        vec![
            ("Capy Canvas", Some(GalleryRoute::Root)),
            ("Studies", Some(GalleryRoute::Stack { name: "Studies".into() })),
            ("Faces", Some(GalleryRoute::Stack { name: "Studies/Faces".into() })),
            ("Eyes", None),
        ]
    );
    let depths: Vec<_> = view
        .sidebar
        .iter()
        .filter_map(|entry| match &entry.kind {
            GallerySidebarKind::Folder { name, .. } => Some((name.as_str(), entry.label.as_str(), entry.depth)),
            _ => None,
        })
        .collect();
    assert_eq!(
        depths,
        vec![("Studies", "Studies", 1), ("Studies/Empty", "Empty", 2), ("Studies/Faces", "Faces", 2), ("Studies/Faces/Eyes", "Eyes", 3)]
    );

    state.route = GalleryRoute::Stack { name: "Studies/Faces/Gone/Deeper".into() };
    state.leave_missing_stack();
    assert_eq!(state.route, GalleryRoute::Stack { name: "Studies/Faces".into() });
}

#[test]
fn returning_from_a_drawing_shows_its_folder_or_the_nearest_one_left() {
    let home = FolderId::primary();
    let mut state = GalleryState {
        screen: ScreenMode::Canvas,
        folders: vec![GalleryFolder { id: home.clone(), role: FolderRole::Primary, kind: GalleryFolderKind::OnDevice, access: GalleryAccessState::Ready }],
        subdirectories: vec![(home.clone(), "Studies".to_owned())],
        drawings: vec![drawing(home.clone(), "Studies/Sky.capy", "Sky", Some("Studies"), 300)],
        ..Default::default()
    };
    let at = |path: &str| GalleryRef { folder: home.clone(), entry: GalleryEntryId::new(path).unwrap() };
    state.return_to_drawing_folder(&at("Studies/Sky.capy"));
    assert_eq!(state.route, GalleryRoute::Stack { name: "Studies".into() });
    state.route = GalleryRoute::Root;
    state.return_to_drawing_folder(&at("Studies/Faces/Gone.capy"));
    assert_eq!(state.route, GalleryRoute::Stack { name: "Studies".into() }, "a deleted folder falls back to its nearest parent");
    state.route = GalleryRoute::Root;
    state.return_to_drawing_folder(&GalleryRef { folder: FolderId("removed".into()), entry: GalleryEntryId::new("Studies/Sky.capy").unwrap() });
    assert_eq!(state.route, GalleryRoute::Root, "a removed location keeps the last view");
    state.screen = ScreenMode::Gallery;
    state.return_to_drawing_folder(&at("Studies/Sky.capy"));
    assert_eq!(state.route, GalleryRoute::Root, "entering the gallery any other way keeps the last view");
}

#[test]
fn gallery_rename_and_prompt_ids_drop_stale_edits_and_cancels() {
    let en = Localizer::shared(UiLanguage::English);
    let home = FolderId::primary();
    let other = FolderId("added-work".into());
    let alpha = GalleryRef { folder: home.clone(), entry: GalleryEntryId::new("Alpha.capy").unwrap() };
    let beta = GalleryRef { folder: home.clone(), entry: GalleryEntryId::new("Beta.capy").unwrap() };
    let one = GalleryRef { folder: home.clone(), entry: GalleryEntryId::new("One.png").unwrap() };
    let two = GalleryRef { folder: home.clone(), entry: GalleryEntryId::new("Two.png").unwrap() };
    let mut state = GalleryState {
        screen: ScreenMode::Gallery,
        route: GalleryRoute::Root,
        active_location: Some(other),
        drawings: vec![
            drawing(home.clone(), "Alpha.capy", "Alpha", None, 100),
            drawing(home.clone(), "Beta.capy", "Beta", None, 90),
        ],
        importables: vec![importable("One.png", None, 50), importable("Two.png", None, 40)],
        ..Default::default()
    };

    assert!(!state.begin_rename(RenameTarget::Stack { name: "Studies".into(), location: None }));
    assert!(state.rename.is_none());

    assert!(state.begin_rename(RenameTarget::Drawing(alpha.clone())));
    let id1 = state.rename.as_ref().unwrap().id;
    assert!(state.begin_rename(RenameTarget::Drawing(beta)));
    let id2 = state.rename.as_ref().unwrap().id;
    assert_ne!(id1, id2);
    assert!(!state.edit_rename(id1, "Wrong".into(), &en));
    assert!(!state.cancel_rename(id1));
    assert_eq!(state.rename.as_ref().map(|d| d.text.as_str()), Some("Beta"));
    assert!(state.edit_rename(id2, "RenamedBeta".into(), &en));
    assert_eq!(state.rename.as_ref().map(|d| d.text.as_str()), Some("RenamedBeta"));
    assert!(state.cancel_rename(id2));
    assert!(state.rename.is_none());

    assert!(state.begin_rename(RenameTarget::Drawing(alpha)));
    let id3 = state.rename.as_ref().unwrap().id;
    assert_ne!(id3, id1);
    assert!(!state.edit_rename(id1, "OldAlpha".into(), &en));

    let p1 = state.open_import_file_prompt(one.clone());
    let p2 = state.open_import_file_prompt(two.clone());
    assert_ne!(p1, p2);
    assert!(state.take_import_file_prompt(p1, None).is_none());
    assert!(state.take_import_file_prompt(p1, Some(&one)).is_none());
    assert!(state.take_import_file_prompt(p2, Some(&one)).is_none());
    assert_eq!(state.take_import_file_prompt(p2, Some(&two)), Some(two));
    assert!(state.take_import_file_prompt(p2, None).is_none());

    let c1 = state.open_copy_file_prompt("A.capy".into());
    let c2 = state.open_copy_file_prompt("B.capy".into());
    assert_ne!(c1, c2);
    assert!(state.take_copy_file_prompt(c1).is_none());
    assert_eq!(state.take_copy_file_prompt(c2).as_deref(), Some("B.capy"));
    assert!(state.take_copy_file_prompt(c2).is_none());
}

#[test]
fn drop_action_resolves_locations_folders_back_cards_and_rejects_mixed_or_invalid_targets() {
    let added = FolderId("added".into());
    let sketch = GalleryRef { folder: added.clone(), entry: GalleryEntryId::new("Studies/Sketch.capy").unwrap() };
    let other = GalleryRef { folder: added.clone(), entry: GalleryEntryId::new("Studies/Other.capy").unwrap() };
    let one_drawing = vec![GalleryItemKey::Drawing { target: sketch.clone() }];
    let mixed = vec![
        GalleryItemKey::Folder { name: "Studies/Sub".into() },
        GalleryItemKey::Drawing { target: sketch.clone() },
    ];
    let folder_only = vec![GalleryItemKey::Folder { name: "Studies/Sub".into() }];
    let other_card = GalleryItem::Drawing(drawing(added.clone(), "Studies/Other.capy", "Other", Some("Studies"), 10));
    let self_card = GalleryItem::Drawing(drawing(added.clone(), "Studies/Sketch.capy", "Sketch", Some("Studies"), 10));
    let stack_card = GalleryItem::Stack(GalleryStack {
        name: "Sub".into(),
        path: "Studies/Sub".into(),
        count: 1,
        cover: None,
        cover_size: None,
        behind: Vec::new(),
        modified_ms: 10,
        status: None,
        has_on_this_device: false,
    });

    let added_sub = GalleryView {
        active_location: Some(added.clone()),
        route: GalleryRoute::Stack { name: "Studies".into() },
        ..GalleryView::default()
    };
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Location(None)),
        Some(GalleryAction::MoveToLocation { targets: vec![sketch.clone()], folder: FolderId::primary() })
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Location(Some(&added))),
        Some(GalleryAction::MoveToLocation { targets: vec![sketch.clone()], folder: added.clone() })
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Folder { folder: None, name: "HomeSub" }),
        None
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Folder { folder: Some(&added), name: "Studies" }),
        None
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Folder { folder: Some(&added), name: "Other" }),
        Some(GalleryAction::Stack { targets: vec![sketch.clone()], into_stack: Some("Other".into()) })
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Card(&other_card)),
        Some(GalleryAction::Stack { targets: vec![other, sketch.clone()], into_stack: None })
    );
    assert_eq!(added_sub.drop_action(&one_drawing, GalleryDropTarget::Card(&self_card)), None);
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Card(&stack_card)),
        Some(GalleryAction::Stack { targets: vec![sketch.clone()], into_stack: Some("Studies/Sub".into()) })
    );
    assert_eq!(
        added_sub.drop_action(&one_drawing, GalleryDropTarget::Back),
        Some(GalleryAction::Unstack { targets: vec![sketch.clone()] })
    );

    let added_root = GalleryView {
        active_location: Some(added.clone()),
        route: GalleryRoute::Root,
        ..GalleryView::default()
    };
    assert_eq!(
        added_root.drop_action(&one_drawing, GalleryDropTarget::Location(None)),
        Some(GalleryAction::MoveToLocation { targets: vec![sketch.clone()], folder: FolderId::primary() })
    );
    assert_eq!(added_root.drop_action(&one_drawing, GalleryDropTarget::Location(Some(&added))), None);
    assert_eq!(added_root.drop_action(&one_drawing, GalleryDropTarget::Back), None);

    let nested = GalleryView {
        active_location: None,
        route: GalleryRoute::Stack { name: "A/B".into() },
        ..GalleryView::default()
    };
    assert_eq!(
        nested.drop_action(&one_drawing, GalleryDropTarget::Location(None)),
        Some(GalleryAction::Stack { targets: vec![sketch.clone()], into_stack: Some(String::new()) })
    );

    let primary_root = GalleryView { active_location: None, route: GalleryRoute::Root, ..GalleryView::default() };
    assert_eq!(primary_root.drop_action(&one_drawing, GalleryDropTarget::Location(None)), None);
    assert_eq!(
        primary_root.drop_action(&one_drawing, GalleryDropTarget::Location(Some(&added))),
        Some(GalleryAction::MoveToLocation { targets: vec![sketch.clone()], folder: added.clone() })
    );

    for items in [&mixed, &folder_only] {
        for target in [
            GalleryDropTarget::Location(None),
            GalleryDropTarget::Location(Some(&added)),
            GalleryDropTarget::Folder { folder: Some(&added), name: "Other" },
            GalleryDropTarget::Back,
            GalleryDropTarget::Card(&other_card),
            GalleryDropTarget::Card(&stack_card),
        ] {
            assert_eq!(added_sub.drop_action(items, target), None);
        }
    }

    let trash = GalleryView { route: GalleryRoute::Trash, ..GalleryView::default() };
    assert_eq!(trash.drop_action(&one_drawing, GalleryDropTarget::Location(None)), None);

    let unavailable = GallerySidebarEntry {
        label: "Offline".into(),
        subtitle: None,
        count: None,
        active: false,
        unavailable: true,
        depth: 0,
        kind: GallerySidebarKind::Location { folder: Some(added), removable: true },
    };
    assert_eq!(GalleryDropTarget::from_sidebar(&unavailable), None);
}

fn unsaved_tab(tab: u64, name: &str, uri: Option<&str>) -> UnsavedTab {
    let en = Localizer::shared(UiLanguage::English);
    let mut file = crate::DocumentFileState::localized(&en);
    file.location = uri.map(|uri| crate::DocumentLocation { uri: uri.into(), name: name.into() });
    file.unsaved_name = uri.is_none().then(|| name.to_owned());
    file.modified = true;
    UnsavedTab { saving: false, version: PictureVersion::of_tab(&file), card: GalleryDrawing::in_tab(tab, &file, [640, 480], &en) }
}

fn gallery_with_open_drawings() -> GalleryState {
    let home = FolderId::primary();
    let opened = |path: &str, name: &str, stack: Option<&str>, tab: u64| GalleryDrawing { open_tab: Some(tab), ..drawing(home.clone(), path, name, stack, 100 - tab) };
    GalleryState {
        listed: true,
        drawings: vec![
            opened("Clean.capy", "Clean", None, 1),
            opened("Jobs/Work/Sky.capy", "Sky", Some("Jobs/Work"), 2),
            opened("Jobs/Tree.capy", "Tree", Some("Jobs"), 3),
            drawing(home.clone(), "Jobs/Closed.capy", "Closed", Some("Jobs"), 40),
            opened("Ideas/Fox.capy", "Fox", Some("Ideas"), 4),
            drawing(home.clone(), "Rest/Moon.capy", "Moon", Some("Rest"), 30),
        ],
        unsaved_tabs: vec![unsaved_tab(7, "Untitled 7", None), unsaved_tab(2, "Sky", None), unsaved_tab(5, "Sky", Some("/media/card/Trip/Sky.capy"))],
        ..located(&[(GalleryFolderKind::Documents { folder_name: None }, GalleryAccessState::Ready)], GalleryRoute::Root)
    }
}

fn names(view: &GalleryView) -> Vec<&str> { view.items.iter().map(GalleryItem::name).collect() }

fn labels(menu: &ContextMenu) -> Vec<Vec<(&str, bool)>> {
    menu.sections.iter().map(|items| items.iter().map(|item| (item.label.as_str(), item.enabled)).collect()).collect()
}

fn gallery_actions(menu: &ContextMenu) -> Vec<GalleryAction> {
    menu.sections.iter().flatten().filter_map(|item| match &item.action { Some(UiAction::Gallery { action }) => Some(action.clone()), _ => None }).collect()
}

#[test]
fn a_card_and_every_folder_around_it_show_its_highest_status() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let statuses = |state: &GalleryState| {
        let view = state.view(GalleryCapabilities::default(), false, &en);
        view.items.iter().map(|item| (item.name().to_owned(), view.status(item))).collect::<BTreeMap<_, _>>()
    };
    let expected = |rows: &[(&str, Option<GalleryStatus>)]| rows.iter().map(|(name, status)| ((*name).to_owned(), *status)).collect::<BTreeMap<_, _>>();
    let (open, unsaved) = (Some(GalleryStatus::Open), Some(GalleryStatus::Unsaved));
    assert_eq!(statuses(&state), expected(&[("Clean", open), ("Jobs", unsaved), ("Ideas", open), ("Rest", None)]));
    state.route = GalleryRoute::Stack { name: "Jobs".into() };
    assert_eq!(statuses(&state), expected(&[("Work", unsaved), ("Tree", open), ("Closed", None)]));
    state.route = GalleryRoute::Root;
    state.unsaved_tabs.clear();
    assert_eq!(statuses(&state)["Jobs"], open, "saving the drawing leaves its folder with an open drawing");
}

#[test]
fn unsaved_lists_every_changed_tab_in_tab_order_with_its_count_and_tells_equal_names_apart() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let entry = |view: &GalleryView| view.sidebar.iter().map(|e| (e.label.clone(), e.count)).rev().take(2).collect::<Vec<_>>();
    assert_eq!(entry(&state.view(Default::default(), false, &en)), [("Recently deleted".into(), Some(0)), ("Unsaved".into(), Some(3))]);
    assert!(state.view(Default::default(), false, &en).places.is_empty(), "a folder shows its drawings as before");

    state.enter_unsaved();
    let view = state.view(Default::default(), false, &en);
    assert_eq!(names(&view), ["Untitled 7", "Sky", "Sky"]);
    assert_eq!(view.title(), "Unsaved (3)");
    assert!(view.items.iter().all(|item| view.status(item) == Some(GalleryStatus::Unsaved)));
    let place = |index: usize| match &view.items[index] { GalleryItem::Drawing(drawing) => view.places.get(&drawing.id).map(String::as_str), _ => None };
    assert_eq!([place(0), place(1), place(2)], [None, Some("Jobs / Work"), Some("Trip")]);
    assert_eq!(view.items[1], GalleryItem::Drawing(state.drawings[1].clone()), "a listed drawing keeps its own card");

    state.unsaved_tabs.clear();
    let view = state.view(Default::default(), false, &en);
    assert_eq!((view.title(), view.empty, view.items.len()), ("Unsaved (0)", true, 0));
    state.listed = false;
    assert!(!state.view(Default::default(), false, &en).empty, "an unread Gallery doesn't say that nothing is unsaved");
}

#[test]
fn a_picture_belongs_to_the_revision_of_a_changed_tab_or_to_the_file() {
    let state = gallery_with_open_drawings();
    let (sky, tree) = (&state.drawings[1], &state.drawings[2]);
    let version = |drawing: &GalleryDrawing| drawing.thumb(&state.unsaved_tabs).map(|thumb| thumb.version);
    assert_eq!(version(sky), Some(state.unsaved_tabs[1].version));
    assert_eq!(version(tree), Some(PictureVersion::File { modified_ms: tree.modified_ms, bytes: tree.bytes }));
    assert_eq!(version(&state.unsaved_tabs[0].card), Some(state.unsaved_tabs[0].version), "a drawing without a file has a picture too");
    assert_eq!(GalleryDrawing { open_tab: None, ..state.unsaved_tabs[0].card.clone() }.thumb(&state.unsaved_tabs), None);
    assert_ne!(unsaved_tab(2, "Sky", None).version, state.unsaved_tabs[1].version, "another session with as many changes is another picture");
    let root = state.view(Default::default(), false, &Localizer::shared(UiLanguage::English));
    let jobs = root.items.iter().find_map(|item| match item { GalleryItem::Stack(stack) if stack.name == "Jobs" => Some(stack), _ => None }).unwrap();
    assert!(jobs.cover.iter().chain(jobs.behind.iter().map(|(thumb, _)| thumb)).any(|thumb| Some(thumb.version) == version(sky)), "a folder shows the same picture");
}

#[test]
fn an_outside_file_without_a_folder_shows_its_name_and_a_new_drawing_says_it_is_unsaved() {
    assert_eq!(unsaved_tab(1, "Sky.psd", Some("content://picker/42")).card.stack.as_deref(), Some("Sky.psd"));
    assert_eq!(unsaved_tab(1, "Untitled", None).card.stack.as_deref(), Some("Unsaved drawing"));
}

#[test]
fn an_unsaved_drawing_in_a_folder_that_is_offline_stays_listed() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    state.folders[0].access = GalleryAccessState::Unreachable;
    state.drawings.clear();
    state.enter_unsaved();
    assert_eq!(names(&state.view(Default::default(), false, &en)), ["Untitled 7", "Sky", "Sky"]);
}

#[test]
fn leaving_unsaved_returns_to_the_folder_before_it_and_the_gallery_reopens_there() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let jobs = GalleryRoute::Stack { name: "Jobs".into() };
    state.route = jobs.clone();
    state.enter_unsaved();
    state.enter_unsaved();
    assert_eq!(state.route, GalleryRoute::Unsaved { back: Box::new(jobs.clone()) });
    let view = state.view(Default::default(), false, &en);
    assert_eq!(path_labels(&view), ["Unsaved (3)"]);
    assert_eq!(view.path_action(0, true), Some(GalleryPathAction::OpenFolderMenu));
    assert_eq!(state.last_view(), LastView::Gallery { location: None, route: jobs.clone() });
    state.leave_route();
    assert_eq!(state.route, jobs);
    state.leave_route();
    assert_eq!(state.route, GalleryRoute::Root);

    state.route = GalleryRoute::Stack { name: "Rest".into() };
    state.enter_unsaved();
    state.drawings.retain(|drawing| drawing.name != "Moon");
    state.leave_route();
    assert_eq!(state.route, GalleryRoute::Root, "a folder that went away meanwhile leaves the nearest one");
}

#[test]
fn coming_back_from_an_unsaved_drawing_stays_in_unsaved_until_it_is_saved() {
    let mut state = gallery_with_open_drawings();
    let sky = state.drawings[1].id.clone();
    state.enter_unsaved();
    state.screen = ScreenMode::Canvas;
    state.return_to_drawing_folder(&sky);
    assert!(state.route.is_unsaved());
    state.unsaved_tabs.clear();
    state.return_to_drawing_folder(&sky);
    assert_eq!(state.route, GalleryRoute::Stack { name: "Jobs/Work".into() });
}

#[test]
fn unsaved_offers_no_new_import_reorder_or_drop() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    state.enter_unsaved();
    let view = state.view(Default::default(), false, &en);
    let save_all = vec![vec![("Save All", true)]];
    assert_eq!(labels(&view.more_menu(&en)), save_all);
    assert_eq!(labels(&view.empty_space_menu(Platform::Gtk, &en)), save_all);
    assert_eq!(labels(&view.current_folder_menu(Platform::Gtk, &en).unwrap()), save_all);
    assert_eq!(new_folder_action(&state.route, None), None);
    let sky = view.items[1].key().unwrap();
    assert!(!state.reorder(std::slice::from_ref(&sky), None));
    assert_eq!(view.drop_action(&[sky], GalleryDropTarget::Folder { folder: None, name: "Rest" }), None);
}

#[test]
fn a_drawing_menu_offers_save_and_discard_only_for_unsaved_changes() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let menu = |state: &GalleryState, name: &str| {
        let view = state.view(Default::default(), false, &en);
        let index = view.items.iter().position(|item| item.name() == name).unwrap();
        view.item_context_menu(index, Platform::Gtk, &en).unwrap()
    };
    assert_eq!(labels(&menu(&state, "Clean"))[0], [("Open", true), ("Save", false), ("Discard Changes", false)]);
    assert!(!labels(&menu(&state, "Jobs")).concat().iter().any(|(label, _)| ["Save", "Discard Changes"].contains(label)), "a folder's own menu stays as it was");
    state.route = GalleryRoute::Stack { name: "Jobs/Work".into() };
    let sky = vec![state.drawings[1].id.clone()];
    let changed = menu(&state, "Sky");
    assert_eq!(labels(&changed)[0], [("Open", true), ("Save", true), ("Discard Changes", true)]);
    assert_eq!(labels(&changed)[1][0], ("Rename", true));
    assert_eq!(gallery_actions(&changed)[1..3], [GalleryAction::Save { targets: sky.clone() }, GalleryAction::DiscardChanges { targets: sky }]);
    state.enter_unsaved();
    assert_eq!(labels(&menu(&state, "Untitled 7")), [[("Open", true), ("Save", true), ("Discard Changes", true)]]);
}

#[test]
fn open_in_new_tab_appears_only_on_closed_pictures_on_every_platform() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let mut deleted = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 10);
    deleted.deleted_ms = Some(100);
    state.drawings.push(deleted);
    state.importables.push(GalleryImportable {
        id: GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Photo.png").unwrap() },
        stack: None,
        modified_ms: 50,
        bytes: 128,
        cloud: CloudState::Local,
        preview_size: None,
    });
    let closed_id = state.drawings[3].id.clone();
    state.route = GalleryRoute::Stack { name: "Jobs".into() };
    for platform in [Platform::Gtk, Platform::Mac, Platform::Windows, Platform::Ios, Platform::Android, Platform::Web] {
        let view = state.view(Default::default(), false, &en);
        let closed_idx = view.items.iter().position(|item| item.name() == "Closed").unwrap();
        let closed_menu = view.item_context_menu(closed_idx, platform, &en).unwrap();
        assert_eq!(
            labels(&closed_menu)[0],
            [("Open", true), ("Save", false), ("Discard Changes", false), ("Open in New Tab", true)],
            "{platform:?}"
        );
        assert_eq!(
            closed_menu.sections[0][3].action,
            Some(UiAction::Gallery { action: GalleryAction::OpenDrawingInNewTab { target: closed_id.clone() } }),
            "{platform:?}"
        );
        let open_idx = view.items.iter().position(|item| item.name() == "Tree").unwrap();
        let open_menu = view.item_context_menu(open_idx, platform, &en).unwrap();
        assert!(!labels(&open_menu).concat().iter().any(|(label, _)| *label == "Open in New Tab"), "{platform:?}");
    }

    state.route = GalleryRoute::Root;
    let view = state.view(Default::default(), false, &en);
    for name in ["Clean", "Jobs", "Photo.png"] {
        let idx = view.items.iter().position(|item| item.name() == name).unwrap();
        let menu = view.item_context_menu(idx, Platform::Gtk, &en).unwrap();
        assert!(!labels(&menu).concat().iter().any(|(label, _)| *label == "Open in New Tab"), "{name}");
    }

    state.route = GalleryRoute::Trash;
    let trash_view = state.view(Default::default(), false, &en);
    let trash_menu = trash_view.item_context_menu(0, Platform::Gtk, &en).unwrap();
    assert!(!labels(&trash_menu).concat().iter().any(|(label, _)| *label == "Open in New Tab"));

    state.route = GalleryRoute::Stack { name: "Jobs".into() };
    state.select_mode = true;
    state.selected.insert(state.drawings[2].id.clone());
    state.selected.insert(closed_id);
    let multi_view = state.view(Default::default(), false, &en);
    let multi_menu = multi_view.item_context_menu(0, Platform::Gtk, &en).unwrap();
    assert!(!labels(&multi_menu).concat().iter().any(|(label, _)| *label == "Open in New Tab"));
}

#[test]
fn the_discard_question_names_one_drawing_or_counts_them_and_states_whether_work_is_kept() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let stamp = crate::EditorStamp { editor: 1, checkpoint: 1, paint: None, undo: vec![0], redo: vec![] };
    let asked = |tabs: &[u64]| tabs.iter().map(|&tab| (tab, stamp.clone())).collect::<Vec<_>>();
    let ask = |state: &mut GalleryState, tabs: &[u64], kept| {
        state.open_discard_prompt(asked(tabs), "Sky".into(), kept);
        state.view(Default::default(), false, &en).import_file_prompt.unwrap()
    };
    let one = ask(&mut state, &[2], true);
    assert_eq!((one.title.as_str(), one.message.as_str()), ("Discard changes to “Sky”?", "Discarded work goes to Recently deleted."));
    assert_eq!((one.confirm_label.as_str(), one.cancel_label.as_str(), one.destructive), ("Discard Changes", "Cancel", true));
    let several = ask(&mut state, &[2, 7], true);
    assert_eq!((several.title.as_str(), several.message.as_str()), ("Discard changes to 2 drawings?", "Discarded work goes to Recently deleted."));
    let one_lost = ask(&mut state, &[2], false);
    assert_eq!((one_lost.title.as_str(), one_lost.message.as_str()), ("Discard changes to “Sky”?", "Changes will be lost if you close without saving."));
    let several_lost = ask(&mut state, &[2, 7], false);
    assert_eq!((several_lost.title.as_str(), several_lost.message.as_str()), ("Discard changes to 2 drawings?", "Changes will be lost if you close without saving."));
    let GalleryAction::ConfirmDiscard { id: first } = one.confirm else { panic!() };
    let GalleryAction::CancelDiscard { id } = several_lost.cancel else { panic!() };
    assert_eq!((state.take_discard_prompt(first), state.take_discard_prompt(id), state.take_discard_prompt(id)), (None, Some(asked(&[2, 7])), None));
}

#[test]
fn a_selection_saves_and_discards_only_its_unsaved_drawings_once_each() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let [clean, sky] = [0, 1].map(|index| state.drawings[index].id.clone());
    let folder = |name: &str| GalleryItemKey::Folder { name: name.into() };
    let head = |state: &GalleryState| {
        let view = state.view(Default::default(), false, &en);
        let menus = [view.bulk_overflow_menu(true, &en), view.bulk_overflow_menu(false, &en), view.selection_context_menu(Platform::Gtk, &en).unwrap()];
        for menu in &menus {
            assert_eq!(gallery_actions(menu)[..2], [GalleryAction::Save { targets: view.selected_unsaved.clone() }, GalleryAction::DiscardChanges { targets: view.selected_unsaved.clone() }]);
        }
        assert_eq!(labels(&menus[0]).len(), 1, "the wide bar's More holds only what the bar has no button for");
        (view.selected_unsaved.clone(), labels(&menus[1])[0].iter().map(|(_, enabled)| *enabled).collect::<Vec<_>>())
    };
    state.start_selecting(GalleryItemKey::Drawing { target: clean });
    assert_eq!(head(&state), (vec![], vec![false, false]));
    state.selected_folders.insert("Rest".into());
    assert_eq!(head(&state).0, [], "a folder without changes adds nothing");
    state.selected_folders.insert("Jobs".into());
    state.selected.insert(sky.clone());
    assert_eq!(head(&state), (vec![sky], vec![true, true]));
    state.clear_selection();
    state.start_selecting(folder("Ideas"));
    assert_eq!(head(&state).0, []);

    let view = state.view(Default::default(), false, &en);
    assert_eq!(labels(&view.bulk_overflow_menu(false, &en)).concat().iter().map(|(label, _)| *label).collect::<Vec<_>>(), ["Save", "Discard Changes", "Duplicate", "Ungroup", "Select All"]);
    assert_eq!(labels(&view.selection_context_menu(Platform::Gtk, &en).unwrap()).concat().iter().map(|(label, _)| *label).collect::<Vec<_>>()[..4], ["Save", "Discard Changes", "Move to folder…", "Duplicate"]);
}

#[test]
fn save_is_dimmed_while_it_would_do_nothing_and_a_batch_shows_its_progress() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    state.enter_unsaved();
    let enabled = |state: &mut GalleryState, saving: usize, batch: Option<[usize; 2]>| {
        for (index, tab) in state.unsaved_tabs.iter_mut().enumerate() { tab.saving = index < saving; }
        state.save_progress = batch;
        let view = state.view(Default::default(), false, &en);
        let rows = |targets: &[GalleryRef]| view.save_items(targets, &en).iter().map(|item| item.enabled).collect::<Vec<_>>();
        let all: Vec<_> = state.unsaved_drawings().map(|drawing| drawing.id.clone()).collect();
        (rows(&all[..1]), rows(&all), view.can_save_all())
    };
    assert_eq!(enabled(&mut state, 0, None), (vec![true, true], vec![true, true], true));
    assert_eq!(enabled(&mut state, 1, None), (vec![false, false], vec![true, false], true));
    assert_eq!(enabled(&mut state, 3, None), (vec![false, false], vec![false, false], false));
    assert_eq!(enabled(&mut state, 0, Some([1, 3])), (vec![true, true], vec![false, true], false));

    let importing = GalleryImportProgressState { batch_id: 1, completed: 0, total: 2, current_name: "B.png".into(), quiet: false };
    state.import_progress = Some(importing);
    let strip = |state: &GalleryState| state.view(Default::default(), false, &en).import_progress.map(|progress| (progress.label, progress.cancel));
    assert_eq!(strip(&state), Some(("Saving 2 of 3".into(), GalleryAction::CancelSaves)));
    state.save_progress = None;
    assert_eq!(strip(&state), Some(("Converting 1 of 2".into(), GalleryAction::CancelImport)));
}

#[test]
fn selecting_in_unsaved_keeps_drawings_without_a_file_and_offers_only_save_discard_and_select_all() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    state.enter_unsaved();
    state.select_mode = true;
    state.select_all_visible();
    state.prune_selection();
    let view = state.view(Default::default(), false, &en);
    assert_eq!((view.selected_count, view.selected_unsaved.len()), (3, 3));
    assert!(view.bulk_actions.is_empty());
    let menu = view.bulk_overflow_menu(false, &en);
    assert_eq!(labels(&menu), [vec![("Save", true), ("Discard Changes", true)], vec![("Select All", true)]]);
    assert_eq!(view.item_context_menu(0, Platform::Gtk, &en), Some(menu));
    state.unsaved_tabs.clear();
    state.prune_selection();
    assert!(state.selected.is_empty(), "a saved drawing leaves the selection with the view");
}

#[test]
fn the_compact_more_menu_starts_with_unsaved_and_save_all() {
    let en = Localizer::shared(UiLanguage::English);
    let mut state = gallery_with_open_drawings();
    let head = |state: &GalleryState| {
        let menu = state.view(Default::default(), false, &en).more_menu(&en);
        (labels(&menu)[0].iter().map(|(label, on)| ((*label).to_owned(), *on)).collect::<Vec<_>>(), gallery_actions(&menu)[..2].to_vec(), menu.sections[1][0].label.clone())
    };
    let actions = vec![GalleryAction::EnterUnsaved, GalleryAction::SaveAll];
    assert_eq!(head(&state), (vec![("Unsaved (3)".into(), true), ("Save All".into(), true)], actions.clone(), "Import…".into()));
    state.unsaved_tabs.clear();
    assert_eq!(head(&state), (vec![("Unsaved (0)".into(), true), ("Save All".into(), false)], actions, "Import…".into()));
}

#[test]
fn discarded_drawing_card_exposes_a_file_picture_version() {
    let card = GalleryDrawing::discarded("copy-1", 42_000, "Sketch".into(), Some([512, 512]), 2048);
    assert!(card.id.is_discarded() && !card.id.has_file());
    assert_eq!(card.picture_version(&[]), Some(PictureVersion::File { modified_ms: 42_000, bytes: 2048 }));
    assert_eq!(card.thumb(&[]), Some(GalleryThumb { id: card.id.clone(), version: PictureVersion::File { modified_ms: 42_000, bytes: 2048 } }));
}
