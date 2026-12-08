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
fn pending_import_schedule_writes_only_on_save_and_leave_and_discards_on_close() {
    let mut pending = GallerySaveSchedule::for_pending_import(1);
    assert!(!pending.is_staged_untouched());
    assert!(pending.is_pending_import_untouched());
    assert!(!pending.is_dirty(1));
    assert_eq!(pending.next_due_ms(1), None);
    assert_eq!(pending.request_write(GallerySaveTrigger::CloseTab, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(pending.request_write(GallerySaveTrigger::SwitchTab, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(pending.request_write(GallerySaveTrigger::IdlePause, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(pending.request_write(GallerySaveTrigger::Background, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(pending.request_write(GallerySaveTrigger::Quit, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(pending.request_write(GallerySaveTrigger::ManualSave, 1, 100), GalleryWriteDisposition::WriteNow);
    assert_eq!(pending.leave_action(1, 100), GalleryLeaveAction::KeepTabAndSave);

    pending.note_edit(1, 1000);
    assert!(pending.is_pending_import_untouched());
    assert_eq!(pending.request_write(GallerySaveTrigger::CloseTab, 1, 2000), GalleryWriteDisposition::Skip);

    pending.note_edit(2, 10_000);
    assert!(!pending.is_pending_import_untouched());
    assert!(pending.is_dirty(2));
    assert_eq!(pending.next_due_ms(2), Some(10_000 + GALLERY_IDLE_SAVE_MS));
    assert_eq!(pending.request_write(GallerySaveTrigger::CloseTab, 2, 10_001), GalleryWriteDisposition::WriteNow);
    assert_eq!(pending.request_write(GallerySaveTrigger::Background, 2, 10_001), GalleryWriteDisposition::WriteNow);
    assert_eq!(pending.request_write(GallerySaveTrigger::Quit, 2, 10_001), GalleryWriteDisposition::WriteNow);

    let mut raster = GallerySaveSchedule::for_pending_import(1);
    raster.note_raster_edit(1, 5_000);
    assert!(!raster.is_pending_import_untouched());
    assert!(raster.is_dirty(1));
    assert_eq!(raster.next_due_ms(1), Some(5_000 + GALLERY_IDLE_SAVE_MS));
    assert_eq!(raster.request_write(GallerySaveTrigger::CloseTab, 1, 5_001), GalleryWriteDisposition::WriteNow);

    let mut saved = GallerySaveSchedule::for_pending_import(1);
    saved.begin_write(1);
    assert!(!saved.is_pending_import_untouched());
    assert_eq!(saved.finish_write(1, true, 1, 200), None);
    assert_eq!(saved.leave_action(1, 300), GalleryLeaveAction::KeepTabClean);
}

#[test]
fn save_schedule_coalesces_pauses_and_discards_untouched_blanks_on_leave() {
    let mut staged = GallerySaveSchedule::for_staged_blank(1);
    assert!(staged.is_staged_untouched());
    assert!(!staged.is_dirty(1));
    assert_eq!(staged.leave_action(1, 500_000), GalleryLeaveAction::DiscardBlankTab);
    assert_eq!(staged.request_write(GallerySaveTrigger::Quit, 1, 500_000), GalleryWriteDisposition::Skip);
    assert_eq!(staged.request_write(GallerySaveTrigger::ManualSave, 1, 100), GalleryWriteDisposition::WriteNow);

    let mut manual = GallerySaveSchedule::for_staged_blank(1);
    assert_eq!(manual.request_write(GallerySaveTrigger::ManualSave, 1, 100), GalleryWriteDisposition::WriteNow);
    manual.begin_write(1);
    assert!(!manual.is_staged_untouched());
    assert_eq!(manual.finish_write(1, true, 1, 200), None);
    assert_eq!(manual.leave_action(1, 300), GalleryLeaveAction::KeepTabClean);

    staged.note_edit(2, 10_000);
    assert!(!staged.is_staged_untouched());
    assert!(staged.is_dirty(2));
    assert_eq!(staged.next_due_ms(2), Some(10_000 + GALLERY_IDLE_SAVE_MS));
    staged.note_edit(2, 10_000 + GALLERY_IDLE_SAVE_MS / 2);
    staged.note_edit(2, 10_000 + GALLERY_IDLE_SAVE_MS);
    assert_eq!(
        staged.next_due_ms(2),
        Some(10_000 + GALLERY_IDLE_SAVE_MS),
        "repeated polls with unchanged checkpoint must not move the idle deadline"
    );
    assert_eq!(
        staged.request_write(GallerySaveTrigger::IdlePause, 2, 10_000 + GALLERY_IDLE_SAVE_MS - 1),
        GalleryWriteDisposition::Skip
    );
    assert_eq!(
        staged.request_write(GallerySaveTrigger::IdlePause, 2, 10_000 + GALLERY_IDLE_SAVE_MS),
        GalleryWriteDisposition::WriteNow
    );
    assert_eq!(staged.leave_action(2, 10_001), GalleryLeaveAction::KeepTabAndSave);
    assert_eq!(staged.request_write(GallerySaveTrigger::Background, 2, 10_001), GalleryWriteDisposition::WriteNow);
    assert_eq!(staged.request_write(GallerySaveTrigger::SwitchTab, 2, 10_001), GalleryWriteDisposition::WriteNow);

    staged.begin_write(2);
    staged.note_edit(3, 15_000);
    assert_eq!(staged.leave_action(3, 15_500), GalleryLeaveAction::KeepTabWaitInFlight);
    assert_eq!(staged.pending_trigger(), Some(GallerySaveTrigger::LeaveToGallery));
    assert_eq!(
        staged.request_write(GallerySaveTrigger::Quit, 3, 16_000),
        GalleryWriteDisposition::DeferUntilInFlightFinishes { wait_for_flush: true }
    );
    assert_eq!(staged.pending_trigger(), Some(GallerySaveTrigger::Quit));
    let follow_up = staged.finish_write(2, true, 3, 17_000);
    assert_eq!(follow_up, Some(GallerySaveTrigger::Quit));
    assert!(follow_up.unwrap().waits_for_flush());
    assert!(staged.is_dirty(3));

    let mut written_file_checkpoint = 2u64;
    if follow_up.is_some() {
        staged.begin_write(3);
        written_file_checkpoint = 3;
        assert_eq!(staged.finish_write(3, true, 3, 18_000), None);
    }
    assert_eq!(written_file_checkpoint, 3);
    assert!(!staged.is_dirty(3));
    assert!(!staged.is_in_flight());
    assert_eq!(staged.next_due_ms(3), None);
    assert_eq!(staged.leave_action(3, 500_000), GalleryLeaveAction::KeepTabClean);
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

    assert_eq!(resolve_save_conflict("Harbour", "iPad", &[], Some(&a), &FileObservation::Present(a.clone())), SaveConflictAction::WriteInPlace);
    assert_eq!(resolve_save_conflict("Harbour", "iPad", &[], Some(&a), &FileObservation::Missing), SaveConflictAction::WriteInPlace);
    assert_eq!(
        resolve_save_conflict("Harbour", "iPad", &["Harbour (iPad)"], Some(&a), &FileObservation::Present(b)),
        SaveConflictAction::WriteConflictCopy { copy_name: "Harbour (iPad) 2".into() }
    );
    assert_eq!(resolve_save_conflict("Harbour", "iPad", &[], Some(&a), &FileObservation::Unreadable), SaveConflictAction::DeferOffline);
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
fn launch_screen_starts_in_gallery_unless_recovered_work_exists() {
    let first_launch_empty = false;
    let first_launch_with_drawings = false;
    let clean_close = false;
    let unclean_stop_nothing_unsaved = false;
    let recovered_work = true;
    assert_eq!(launch_screen(first_launch_empty), ScreenMode::Gallery);
    assert_eq!(launch_screen(first_launch_with_drawings), ScreenMode::Gallery);
    assert_eq!(launch_screen(clean_close), ScreenMode::Gallery);
    assert_eq!(launch_screen(unclean_stop_nothing_unsaved), ScreenMode::Gallery);
    assert_eq!(launch_screen(recovered_work), ScreenMode::Canvas);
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

    let items = state.visible_items(&en);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].name(), "Local");
    assert_eq!(items[1].name(), "Work");
    assert_eq!(items[2].name(), "A");
    let GalleryItem::Stack(stack) = &items[1] else { panic!("expected stack") };
    assert_eq!(stack.count, 2);
    assert!(!stack.is_trash);
    assert!(stack.has_on_this_device);

    let caps = GalleryCapabilities { show_in_files: true, share_files: true, folder_picker: true };
    let local_menu = state.item_context_menu(&items[0], Platform::Mac, caps, &en);
    assert!(local_menu.sections.iter().flatten().any(|item| item.label == "Move to iCloud Drive"));
    assert!(local_menu.sections.iter().flatten().any(|item| item.label == "Show in Finder"));

    let primary_menu = state.item_context_menu(&items[2], Platform::Windows, caps, &en);
    assert!(!primary_menu.sections.iter().flatten().any(|item| item.label == "Move to iCloud Drive"));
    assert!(primary_menu.sections.iter().flatten().any(|item| item.label == "Show in Explorer"));

    let mut deleted = drawing(FolderId::primary(), ".recently-deleted/Old.capy", "Old", None, 100);
    deleted.deleted_ms = Some(400);
    state.drawings.push(deleted);
    let with_trash = state.visible_items(&en);
    assert_eq!(with_trash.len(), 4);
    assert!(matches!(&with_trash[3], GalleryItem::Stack(s) if s.is_trash && s.count == 1));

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
fn pre_gallery_built_in_layouts_receive_gallery_once_and_respect_user_removal() {
    use crate::{CommandId, HeaderItem, HeaderZone, Panel, ToolbarControl, WorkspacePreset};
    let gallery_control = ToolbarControl::Command { command: CommandId::Gallery };
    for preset in WorkspacePreset::ALL {
        let mut legacy = preset.layout(Platform::Gtk);
        legacy.gallery_placed = false;
        for zone in &mut legacy.header.zones {
            zone.retain(|e| e.item != HeaderItem::Tool { control: gallery_control });
        }
        for panel in &mut legacy.panels {
            if let Ok(tiles) = panel.tiles_mut() {
                tiles.retain(|t| t.control != gallery_control);
            }
        }
        assert!(!legacy.has_gallery_command());
        legacy.resolve_gallery_defaults(preset).unwrap();
        assert!(legacy.gallery_placed);
        assert!(legacy.has_gallery_command());
        legacy.validate().unwrap();
        match preset {
            WorkspacePreset::Painter => {
                let left: Vec<_> = legacy.header.zones[HeaderZone::Left.index()].iter().map(|e| e.item).collect();
                let g = left.iter().position(|i| *i == HeaderItem::Tool { control: gallery_control }).unwrap();
                let m = left.iter().position(|i| *i == HeaderItem::Menu).unwrap();
                assert_eq!(g + 1, m);
            }
            WorkspacePreset::Illustrator => {
                let cmds: Vec<_> = legacy.panel(Panel::Commands).unwrap().tiles().iter().map(|t| t.control).collect();
                assert_eq!(cmds[0], gallery_control);
                assert_eq!(cmds[1], ToolbarControl::Command { command: CommandId::OneFingerDrag });
            }
            WorkspacePreset::Photographer => {
                let cmds: Vec<_> = legacy.panel(Panel::Commands).unwrap().tiles().iter().map(|t| t.control).collect();
                assert_eq!(cmds[0], gallery_control);
                assert_eq!(cmds[1], ToolbarControl::Command { command: CommandId::NewDocument });
            }
        }
        for zone in &mut legacy.header.zones {
            zone.retain(|e| e.item != HeaderItem::Tool { control: gallery_control });
        }
        for panel in &mut legacy.panels {
            if let Ok(tiles) = panel.tiles_mut() {
                tiles.retain(|t| t.control != gallery_control);
            }
        }
        legacy.resolve_gallery_defaults(preset).unwrap();
        assert!(!legacy.has_gallery_command(), "explicit user removal must not be re-added");
    }
}

#[test]
fn gallery_drawings_close_without_prompt_while_external_drawings_still_ask() {
    use crate::{DocumentRequest, HostRequestKind, LayerAction, session::test_support::{layer, session}};
    let mut gallery_session = session(Platform::Gtk);
    gallery_session.set_document_origin(DocumentOrigin::Gallery {
        folder: FolderId::primary(),
        entry: GalleryEntryId::new("Study.capy").unwrap(),
    }).unwrap();
    layer(&mut gallery_session, LayerAction::New { group: false, clipped: false });
    assert!(gallery_session.state().document_file.modified);
    gallery_session.request_document_close().unwrap();
    assert!(gallery_session.state().document_file.close_ready);
    assert!(!gallery_session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ConfirmClose { .. } })));

    let mut external_session = session(Platform::Gtk);
    layer(&mut external_session, LayerAction::New { group: false, clipped: false });
    external_session.request_document_close().unwrap();
    assert!(!external_session.state().document_file.close_ready);
    assert!(external_session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ConfirmClose { .. } })));

    let untitled_state = external_session.capture_session().unwrap().state;
    assert!(untitled_state.upgrades_to_gallery());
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

    state.folders[0].access = GalleryAccessState::ReconnectAvailable;
    assert_eq!(state.save_folder_id(), FolderId::primary());
    assert_eq!(state.move_to_primary_label(&en).as_deref(), Some("Move to Dokumente"));
    assert!(state.banner_view(&en).is_some());

    state.folders[0].access = GalleryAccessState::SafariEvictionRisk;
    assert_eq!(state.save_folder_id(), FolderId::primary());

    state.folders[0].access = GalleryAccessState::Ready;
    assert_eq!(state.save_folder_id(), FolderId::primary());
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
fn gallery_empty_state_waits_for_listing_saves_creation_and_pending_tiles() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities::default();
    let mut state = GalleryState::default();

    assert!(!state.view(caps, false, &en).empty, "unlisted gallery must not flash empty state");

    state.listed = true;
    assert!(state.view(caps, false, &en).empty, "listed empty gallery with nothing open or saving shows empty state");

    state.saving_count = 1;
    assert!(!state.view(caps, false, &en).empty);
    state.saving_count = 0;

    state.creating_new = true;
    assert!(!state.view(caps, false, &en).empty);
    state.creating_new = false;

    let pending_id = GalleryRef::pending(FolderId::primary(), 7);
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
    });
    let view = state.view(caps, true, &en);
    assert!(!view.empty);
    assert_eq!(view.items.len(), 1);
    assert_eq!(view.items[0].name(), "Untitled 1");
    assert_eq!(state.existing_names_in_scope(None), vec!["Untitled 1"]);

    let mut saved = drawing(FolderId::primary(), "Untitled 1.capy", "Untitled 1", None, 600);
    saved.open_tab = Some(7);
    state.drawings.push(saved);
    let deduped = state.view(caps, true, &en);
    assert_eq!(deduped.items.len(), 1, "saved drawing supersedes pending tile for the same tab");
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
    assert!(
        phone_session
            .state()
            .phone_presentation([412.0, 891.0])
            .expect("phone layout resolves")
            .gallery
            .width
            > 0.0
    );
    let _ = phone_session.set_gallery_available(false);
    let phone = phone_session
        .state()
        .phone_presentation([412.0, 891.0])
        .expect("phone layout resolves");
    assert_eq!(phone.gallery.width, 0.0, "phone bar must hide Gallery when unavailable");
    assert_eq!(phone.gallery_hit.width, 0.0);
    assert!(phone.size.width > 0.0 && phone.strength.width > 0.0);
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
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true };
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
fn gallery_path_appends_stacks_and_recently_deleted_and_links_only_the_root() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true };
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
    assert_eq!(
        trash.view(caps, false, &en).path,
        [segment("Documents", None), segment("Capy Canvas", Some(GalleryRoute::Root)), segment("Recently deleted", None)]
    );

    let web = located(&[(GalleryFolderKind::Browser, GalleryAccessState::Ready)], GalleryRoute::Stack { name: "Ideas".into() });
    assert_eq!(
        web.view(caps, false, &en).path,
        [segment("Browser storage", None), segment("Capy Canvas", Some(GalleryRoute::Root)), segment("Ideas", None)]
    );
}

#[test]
fn quick_new_uses_last_size_used_or_startup_sheet_and_menu_offers_recent_saved_and_more_sizes() {
    let en = Localizer::shared(UiLanguage::English);
    let screen = Some(crate::ScreenInfo { extent: [2560, 1440], ppi: Some(144) });

    let empty = crate::NewDocumentSettings::default();
    assert_eq!(
        empty.quick_new_setup(screen),
        crate::new_drawing::startup_setup(screen),
        "with no history + New must use the startup sheet rather than default A4"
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
        with_history.quick_new_setup(screen),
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
    assert_eq!(
        actions.last(),
        Some(&&UiAction::Gallery { action: GalleryAction::CreateNew }),
        "menu must end with More sizes… opening the New drawing dialog"
    );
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

    let desktop_caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true };
    let view = state.view(desktop_caps, false, &en);
    let labels: Vec<_> = view
        .sidebar
        .iter()
        .map(|e| (e.label.as_str(), e.subtitle.as_deref(), e.count, e.nested, e.unavailable))
        .collect();
    assert_eq!(
        labels,
        vec![
            ("Capy Canvas", Some("Documents"), Some(2), false, false),
            ("Studies", None, Some(1), true, false),
            ("Art", Some("Nextcloud"), Some(2), false, false),
            ("Ink", None, Some(1), true, false),
            ("Old sketches", Some("USB drive").and(Some("Not connected")), None, false, true),
            ("Add folder…", None, None, false, false),
            ("Recently deleted", None, Some(2), false, false),
        ]
    );

    let firefox_caps = GalleryCapabilities { show_in_files: false, share_files: false, folder_picker: false };
    let firefox_view = state.view(firefox_caps, false, &en);
    assert!(
        !firefox_view.sidebar.iter().any(|e| matches!(e.kind, GallerySidebarKind::AddFolder)),
        "Add folder… must be hidden when folder_picker is unavailable"
    );

    let mut trash_state = state.clone();
    trash_state.route = GalleryRoute::Trash;
    let trash_view = trash_state.view(desktop_caps, false, &en);
    assert_eq!(trash_view.items.len(), 2, "Recently deleted aggregates across all locations");
}

#[test]
fn path_click_actions_and_context_menus_follow_platform_and_item_rules() {
    let en = Localizer::shared(UiLanguage::English);
    let caps = GalleryCapabilities { show_in_files: true, share_files: false, folder_picker: true };
    let no_reveal = GalleryCapabilities { show_in_files: false, share_files: true, folder_picker: true };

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
    assert_eq!(desktop.path_action(0, true), Some(GalleryPathAction::RevealRoot));
    assert_eq!(desktop.path_action(0, false), Some(GalleryPathAction::OpenSidebar));
    assert_eq!(
        desktop.path_action(1, true),
        Some(GalleryPathAction::Navigate { folder: None, route: GalleryRoute::Root })
    );
    assert_eq!(desktop.path_action(2, true), Some(GalleryPathAction::OpenFolderMenu));

    let tablet = state.view(no_reveal, false, &en);
    assert_eq!(tablet.path_action(0, true), Some(GalleryPathAction::OpenSidebar));

    let empty_linux = desktop.empty_space_menu(Platform::Gtk, &en);
    let empty_labels: Vec<&str> = empty_linux.sections.iter().flatten().map(|i| i.label.as_str()).collect();
    assert_eq!(empty_labels, vec!["New drawing", "New folder", "Import…", "Show in Files"]);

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
    assert_eq!(m_labels, vec!["Move to folder…", "Duplicate", "Export…", "Delete"]);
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
