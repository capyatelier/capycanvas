use std::sync::Arc;

use ctk::{
    Component, Components, EdgeInsets, Interaction, LocalHit, PaintCtx, SceneAssembly, ScrollAreaKey,
    StableTransformPool, SurfaceTone, TiledEdges, WindowCapabilities, WindowChromeState, WindowControlButton,
    WindowControlLabels, WindowControlOrder, WindowControlsCatalog,
};
use ctk_scene::{DrawCmd, Rect, TransformTree};
use layer_ui::gallery::CloudState;

use super::*;
use crate::CapyWindowControl;
use crate::components::breadcrumb::Crumb;

struct Probe<F>(Option<F>);

impl<F: FnMut(&mut PaintCtx<'_, LocalHit, u8>)> Component for Probe<F> {
    type Key = u8;
    type BuildCtx<'a> = ();
    type EventCtx<'a> = ();
    type Target = LocalHit;
    type Msg = ();
    fn key(&self) -> u8 {
        0
    }
    fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
        if let Some(f) = self.0.as_mut() {
            f(out);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grid {
    Drawings,
    Tiles,
    EmptyTrash,
}

const TRASH_NOTE: &str = "Drawings here are removed after 30 days.";
const STACK_PATH: &str = "Sketchbook";

fn picture(texture: Option<u64>, aspect: Option<f32>) -> GalleryStackPicture {
    GalleryStackPicture { texture, aspect }
}

fn folder(detail: &'static str, path: &'static str, cover: Option<GalleryStackPicture>, behind: [Option<GalleryStackPicture>; 2]) -> GalleryStackSpec<'static> {
    GalleryStackSpec {
        id: GalleryCardId::from_raw(ctk::hash_key(("gallery-stack", path, detail)).max(1)).unwrap(),
        title: "Sketchbook",
        detail,
        a11y_label: "Sketchbook",
        path,
        cover,
        behind,
        status: None,
        in_fallback: false,
        selected: false,
    }
}

fn tiles_folders() -> [GalleryStackSpec<'static>; 3] {
    [
        folder("0 drawings", STACK_PATH, None, [None; 2]),
        folder("1 drawing", STACK_PATH, Some(picture(Some(11), Some(0.75))), [None; 2]),
        folder("4 drawings", STACK_PATH, Some(picture(Some(12), Some(1.5))), [Some(picture(Some(15), Some(0.75))), Some(picture(None, None))]),
    ]
}

struct Bar {
    grid: Grid,
    viewport: [f32; 2],
    phone: bool,
    rtl: bool,
    order: WindowControlOrder,
    capabilities: WindowCapabilities,
    conventions: ctk::WindowConventions,
    path: Vec<(&'static str, bool)>,
    plain_place: bool,
    select_mode: bool,
    sidebar_progress: f32,
    sidebar_expanded: bool,
    sidebar_folders: usize,
    sidebar_scroll_y: f32,
    sidebar_scrollbar: Option<ctk::widget::ScrollbarPresentation>,
    scroll_y: f32,
    chrome_hidden: bool,
    hover: Option<GalleryPart>,
    import_menu: bool,
    import_label: &'static str,
    files_label: Option<&'static str>,
    language: Option<layer_ui::UiLanguage>,
    save_all: Option<bool>,
    status: Option<GalleryStatus>,
}

impl Bar {
    fn desktop(width: f32, path: &[(&'static str, bool)]) -> Self {
        Self {
            grid: Grid::Drawings,
            viewport: [width, 900.0],
            phone: false,
            rtl: false,
            order: WindowControlOrder::RIGHT,
            capabilities: WindowCapabilities::default(),
            conventions: ctk::WindowConventions::default(),
            path: path.to_vec(),
            plain_place: false,
            select_mode: false,
            sidebar_progress: 0.0,
            sidebar_expanded: true,
            sidebar_folders: 1,
            sidebar_scroll_y: 0.0,
            sidebar_scrollbar: None,
            scroll_y: 0.0,
            chrome_hidden: false,
            hover: None,
            import_menu: false,
            import_label: "Import",
            files_label: None,
            language: None,
            save_all: None,
            status: None,
        }
    }

    fn phone(width: f32, path: &[(&'static str, bool)]) -> Self {
        Self { viewport: [width, 780.0], phone: true, ..Self::desktop(width, path) }
    }

    fn clone_shape(&self) -> Self {
        Self { path: self.path.clone(), ..*self }
    }

    fn mount(&self, theme: &CapyTheme) -> GalleryMountedLayout {
        self.mount_scene(theme).0
    }

    fn mount_scene(&self, theme: &CapyTheme) -> (GalleryMountedLayout, SceneAssembly<LocalHit, u8>) {
        let (out, assembly, _) = self.mount_scene_a11y(theme);
        (out, assembly)
    }

    fn mount_scene_a11y(&self, theme: &CapyTheme) -> (GalleryMountedLayout, SceneAssembly<LocalHit, u8>, accesskit::TreeUpdate) {
        CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        use layer_ui::MessageId as Id;
        let loc = self.language.map(layer_ui::Localizer::shared);
        let [select, done, select_all, count, share, duplicate, stack, move_to, ungroup, delete, new, import, files, empty_trash, save_all] = [
            (Id::GALLERY_SELECT, "Select"),
            (Id::GALLERY_SELECT_DONE, "Done"),
            (Id::GALLERY_SELECT_ALL, "Select All"),
            (Id::GALLERY_SELECTED_COUNT, "2 selected"),
            (Id::GALLERY_BULK_EXPORT, "Export…"),
            (Id::GALLERY_ACTION_DUPLICATE, "Duplicate"),
            (Id::GALLERY_BULK_STACK, "Stack"),
            (Id::GALLERY_ACTION_MOVE_TO_FOLDER, "Move to folder…"),
            (Id::GALLERY_ACTION_UNGROUP, "Ungroup"),
            (Id::GALLERY_ACTION_DELETE, "Delete"),
            (Id::GALLERY_NEW_DRAWING, "New"),
            (Id::GALLERY_IMPORT, self.import_label),
            (Id::GALLERY_FILES_ALL, self.files_label.unwrap_or_default()),
            (Id::GALLERY_ACTION_EMPTY_DELETED, ""),
            (Id::GALLERY_SAVE_ALL, "Save All"),
        ]
        .map(|(id, label)| {
            let mut args = layer_ui::FluentArgs::new();
            args.set("count", 188);
            args.set("folder", "Capy Canvas");
            loc.as_ref().map_or_else(|| label.to_owned(), |loc| loc.format(id, &args))
        });
        let labels = WindowControlLabels::<Arc<str>> {
            minimize: "Minimize".into(),
            maximize: "Maximize".into(),
            restore: "Restore".into(),
            close: "Close".into(),
        };
        let crumbs: Vec<Crumb<'_>> = self
            .path
            .iter()
            .enumerate()
            .map(|(index, &(label, link))| Crumb { id: index as u64, label, link, actionable: !(self.plain_place && index == 0) })
            .collect();
        let pool = StableTransformPool::new();
        let folder_labels: Vec<String> = (1..=self.sidebar_folders)
            .map(|i| if i == 1 { "Studies".to_owned() } else { format!("Issue {i:02}") })
            .collect();
        let row = |id, label, subtitle, count, active, unavailable, depth| GallerySidebarItemSpec {
            id,
            label,
            subtitle,
            count,
            active,
            unavailable,
            depth,
            expanded: None,
            is_add: false,
            is_unsaved: false,
            is_trash: false,
            reconnect_label: "Reconnect",
        };
        let mut sidebar_items = vec![GallerySidebarItemSpec {
            expanded: Some(self.sidebar_expanded),
            ..row(0, "Capy Canvas", Some("Documents on this device"), Some(24), true, false, 0)
        }];
        sidebar_items.extend(folder_labels.iter().enumerate().map(|(i, label)| row((i + 1) as u64, label.as_str(), None, Some(4), false, false, 1)));
        let next_id = (self.sidebar_folders + 1) as u64;
        sidebar_items.extend([
            row(next_id, "Old sketches", Some("Not connected"), None, false, true, 0),
            GallerySidebarItemSpec { is_add: true, ..row(next_id + 1, "Add folder", None, None, false, false, 0) },
            GallerySidebarItemSpec { is_unsaved: true, ..row(UNSAVED_ROW, "Unsaved", None, Some(2), false, false, 0) },
            GallerySidebarItemSpec { is_trash: true, ..row(next_id + 2, "Recently deleted", None, Some(3), false, false, 0) },
        ]);
        let drawing = |key, preview_texture| GalleryDrawingSpec {
            id: GalleryCardId::from_raw(key),
            title: "Harbor study",
            detail: "2,400 × 1,600",
            a11y_label: "Harbor study",
            preview_texture,
            paper_color: None,
            aspect_ratio: Some(1.5),
            status: self.status,
            in_fallback: false,
            cloud: CloudState::Local,
            selected: false,
            has_import_notes: false,
            importing: false,
        };
        let items: Vec<GalleryItemSpec<'_>> = match self.grid {
            Grid::Drawings => (0..4u64).map(|i| GalleryItemSpec::Drawing(drawing(i + 1, None))).collect(),
            Grid::Tiles => tiles_folders().into_iter().map(|folder| GalleryItemSpec::Stack(GalleryStackSpec { status: self.status, ..folder })).chain([
                GalleryItemSpec::Drawing(drawing(101, Some(13))),
                GalleryItemSpec::Drawing(drawing(102, None)),
                GalleryItemSpec::Importable(GalleryImportableSpec {
                    id: GalleryCardId::from_raw(201),
                    title: "Harbour at dusk.png",
                    badge: "PNG",
                    a11y_label: "Harbour at dusk.png",
                    icon: "layer-image-symbolic",
                    preview_texture: Some(14),
                    aspect_ratio: Some(1.5),
                }),
                GalleryItemSpec::Importable(GalleryImportableSpec {
                    id: GalleryCardId::from_raw(202),
                    title: "Poster.psd",
                    badge: "PSD",
                    a11y_label: "Poster.psd",
                    icon: "layer-layers-symbolic",
                    preview_texture: None,
                    aspect_ratio: None,
                }),
            ]).collect(),
            Grid::EmptyTrash => Vec::new(),
        };
        let content = GalleryScreenContent {
            viewport: self.viewport,
            safe_area: EdgeInsets::default(),
            keyboard_height: 0.0,
            phone: self.phone,
            rtl: self.rtl,
            chrome: WindowChromeState::from_flags(false, false, TiledEdges::default(), self.capabilities).with_conventions(self.conventions),
            window_control_order: self.order,
            window_control_labels: &labels,
            path: &crumbs,
            nested: self.save_all.is_some() || self.path.iter().any(|(_, link)| *link),
            zen_icon: "capy-looking-up",
            back_label: "Back",
            more_label: "More",
            new_label: &new,
            new_drawing_label: "New drawing",
            is_trash: self.grid == Grid::EmptyTrash,
            trash_note: (self.grid == Grid::EmptyTrash).then_some(TRASH_NOTE),
            empty_trash_label: (self.grid == Grid::EmptyTrash && !empty_trash.is_empty()).then_some(&empty_trash),
            empty_trash_enabled: false,
            select_mode: self.select_mode,
            select_label: &select,
            files_label: (!files.is_empty() && self.save_all.is_none()).then_some(&files),
            done_label: &done,
            select_all_label: &select_all,
            selection_count_label: self.select_mode.then_some(&count),
            has_selection: self.select_mode,
            chrome_progress: if self.chrome_hidden { 0.0 } else { 1.0 },
            import_label: &import,
            share_label: Some(&share),
            duplicate_label: &duplicate,
            stack_label: &stack,
            move_to_primary_label: Some(&move_to),
            ungroup_label: Some(&ungroup),
            delete_label: &delete,
            can_share_selection: true,
            can_duplicate_selection: true,
            can_stack_selection: true,
            can_move_selection: true,
            can_import: self.save_all.is_none(),
            import_menu: self.import_menu,
            can_create: self.save_all.is_none(),
            can_select: true,
            save_all: self.save_all.map(|enabled| (save_all.as_str(), enabled)),
            banner: None,
            import_progress: None,
            empty_note: (self.grid == Grid::EmptyTrash).then_some("No drawings"),
            hidden_hero_index: None,
            sidebar_progress: self.sidebar_progress,
            sidebar_width: layer_ui::gallery::SIDEBAR_WIDTH,
            sidebar_items: &sidebar_items,
            sidebar_scroll_offset_y: self.sidebar_scroll_y,
            sidebar_drop_target: None,
            items: &items,
            rename: None,
            drop_target: None,
            drag_ghost: None,
            arrangement: None,
            scroll_key: ScrollAreaKey(1),
            scroll_offset_y: self.scroll_y,
            scrollbar_presentation: None,
            sidebar_scrollbar_presentation: self.sidebar_scrollbar,
            scroll_transforms: &pool,
            a11y_root_label: "Capy Canvas",
            a11y_grid_label: "Capy Canvas",
            a11y_busy: false,
            open_badge: "Open",
            unsaved_badge: "Unsaved",
            device_badge: "App storage",
            cloud_badge: "Not downloaded",
            downloading_badge: "Downloading…",
            import_notes_badge: "Import notes",
        };
        let build = |hover: Option<GalleryPart>, mount_hint: Option<ctk::MountId>| {
            let mut out = None;
            let mut mounted_at = None;
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            if let (Some(part), Some(mount)) = (hover, mount_hint) {
                comps.set_hover(Some((0u8, LocalHit { mount, local: ctk::LocalHitId(0), part_key: part.key() })));
            }
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                let mount = ctx.mount_id(&0).expect("probe mount");
                mounted_at = Some(mount);
                out = Some(mount_gallery_screen(ctx, 0u8, mount, theme, &content).1);
            })));
            let mut assembly = SceneAssembly::new(TransformTree::new(), self.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), self.viewport, 1.0, &mut target);
            let mut tree = ctk::TreeBuilder::new(
                crate::components::header::ids::ROOT_NODE_ID,
                crate::components::header::ids::ROOT_NODE_ID,
            );
            tree.push_child(
                crate::components::header::ids::ROOT_NODE_ID,
                crate::components::header::ids::DRAWING_WORKSPACE_ROOT_NODE_ID,
                accesskit::Node::new(accesskit::Role::GenericContainer),
            );
            let a11y = comps.build_accessibility(&(), tree, accesskit::Node::new(accesskit::Role::Window));
            drop(comps);
            (out.expect("gallery mounted"), assembly, a11y, mounted_at)
        };
        let (out, assembly, a11y, mount) = build(None, None);
        match self.hover {
            Some(part) => {
                let (hovered, assembly, a11y, again) = build(Some(part), mount);
                assert_eq!(again, mount, "a fresh probe mounts at the same id");
                (hovered, assembly, a11y)
            }
            None => (out, assembly, a11y),
        }
    }
}

fn centre_y(rect: Rect) -> f32 {
    rect.y + rect.height * 0.5
}

fn assert_disjoint(parts: &[(GalleryPart, Rect)]) {
    for (i, (a, ra)) in parts.iter().enumerate() {
        for (b, rb) in &parts[i + 1..] {
            let overlap = ra.intersect(*rb);
            assert!(overlap.width <= 0.01 || overlap.height <= 0.01, "{a:?} {ra:?} overlaps {b:?} {rb:?}");
        }
    }
}

const UNSAVED_ROW: u64 = 900;
const ROOT: &[(&str, bool)] = &[("Documents", false), ("Capy Canvas", false)];
const STACK: &[(&str, bool)] = &[("Documents", false), ("Capy Canvas", true), ("Sketchbook", false)];
const LONG: &[(&str, bool)] = &[
    ("Documents", false),
    ("Capy Canvas", true),
    ("Watercolour studies from the summer residency in the mountains", false),
];

#[test]
fn every_gallery_bar_control_shares_the_bar_centre_with_the_window_controls() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for order in [WindowControlOrder::RIGHT, WindowControlOrder::from_decoration_layout("close,minimize,maximize:").unwrap()] {
            for select_mode in [false, true] {
                let bar = Bar { order, select_mode, ..Bar::desktop(1440.0, STACK) };
                let mounted = bar.mount(&theme);
                let centre = centre_y(mounted.spec.top_bar);
                let parts = &mounted.bar_parts;
                let windows = parts.iter().filter(|(p, _)| matches!(p, GalleryPart::WindowControl(_))).count();
                assert_eq!(windows, 3, "{parts:?}");
                assert!(parts.iter().any(|(p, _)| *p == GalleryPart::Capy));
                assert!(parts.iter().any(|(p, _)| *p == GalleryPart::NewDrawing) != select_mode);
                for (part, rect) in parts {
                    assert!((centre_y(*rect) - centre).abs() < 0.01, "{part:?} {rect:?} is off the bar centre {centre}");
                }
                assert_disjoint(parts);
            }
        }
    }
}

#[test]
fn gallery_bar_actions_keep_even_gaps() {
    let mounted = Bar::desktop(1440.0, ROOT).mount(&CapyTheme::dark_default());
    let rect = |part| part_rect(&mounted.bar_parts, part).unwrap();
    let (select, import, new) = (rect(GalleryPart::SelectToggle), rect(GalleryPart::Import), rect(GalleryPart::NewDrawing));
    assert_eq!(import.x - select.max_x(), gm::BAR_GAP);
    assert_eq!(new.x - import.max_x(), gm::BAR_GAP);
    for button in [select, import] {
        assert_eq!(button.height, gm::BAR_BUTTON_HEIGHT);
    }
}

#[test]
fn the_import_menu_button_matches_the_files_menu_and_fits_tablet_bars_in_every_language() {
    for &language in layer_ui::localization::SHIPPED_LANGUAGES {
        let loc = layer_ui::Localizer::shared(language);
        let text = |id| -> &'static str { Box::leak(loc.text(id).to_string().into_boxed_str()) };
        let (import_label, files_label) = (text(layer_ui::MessageId::GALLERY_IMPORT), Some(text(layer_ui::MessageId::GALLERY_FILES_ALL)));
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for width in [744.0_f32, 1024.0] {
                let bar = |import_menu| Bar { import_menu, import_label, files_label, capabilities: NO_WINDOW_CONTROLS, ..Bar::desktop(width, STACK) };
                let plain = bar(false).mount(&theme);
                let (menu, scene) = bar(true).mount_scene(&theme);
                let case = format!("{language:?} dark={} at {width}", theme.palette.dark);
                let rect = |mounted: &GalleryMountedLayout, part| part_rect(&mounted.bar_parts, part).unwrap_or_else(|| panic!("{case}: {part:?}"));
                let (import, files) = (drawn_button(&scene.list.commands, rect(&menu, GalleryPart::Import)), drawn_button(&scene.list.commands, rect(&menu, GalleryPart::Files)));
                assert_eq!((import.face, import.icon_tint), (files.face, files.icon_tint), "{case}: Import draws like the Files menu button");
                assert!(import.icon_tint.is_some() && rect(&menu, GalleryPart::Import).width > rect(&plain, GalleryPart::Import).width, "{case}");
                assert_disjoint(&menu.bar_parts);
                for (part, r) in &menu.bar_parts {
                    assert!(r.x >= 0.0 && r.max_x() <= width, "{case}: {part:?} {r:?}");
                }
                assert!(menu.bar_parts.iter().any(|(part, _)| matches!(part, GalleryPart::Crumb(_))), "{case}: the path still shows");
            }
        }
    }
    let phone = |import_menu| Bar { import_menu, ..Bar::phone(360.0, ROOT) }.mount(&CapyTheme::dark_default()).bar_parts;
    assert_eq!(phone(true), phone(false), "the phone bar keeps Import in More");
}

#[test]
fn long_gallery_path_collapses_without_overlapping_the_actions_at_800() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for path in [ROOT, STACK, LONG] {
            let mounted = Bar::desktop(800.0, path).mount(&theme);
            let parts = &mounted.bar_parts;
            assert_disjoint(parts);
            let crumbs: Vec<_> = parts.iter().filter(|(p, _)| matches!(p, GalleryPart::Crumb(_))).collect();
            assert!(!crumbs.is_empty(), "{path:?}");
            let capy = parts.iter().find(|(p, _)| *p == GalleryPart::Capy).unwrap().1;
            let select = parts.iter().find(|(p, _)| *p == GalleryPart::SelectToggle).unwrap().1;
            for (_, crumb) in &crumbs {
                assert!(crumb.x >= capy.max_x() && crumb.max_x() <= select.x, "{crumb:?} between {capy:?} and {select:?}");
            }
            if path == LONG {
                assert!(crumbs.iter().any(|(p, _)| *p == GalleryPart::Crumb(1)), "the root stays reachable: {crumbs:?}");
            }
        }
    }
}

const NO_WINDOW_CONTROLS: WindowCapabilities = WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false };

fn drawn_text(run: &ctk_scene::TextRun) -> Rect {
    let natural = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(&run.text, run.style()))).width;
    let rect = run.rect;
    if rect.width <= 0.0 {
        return Rect::new(rect.x, rect.y, natural, rect.height);
    }
    let width = natural.min(rect.width);
    let slack = rect.width - width;
    let inset = match run.align {
        ctk_scene::TextAlign::Start => 0.0,
        ctk_scene::TextAlign::Center => slack * 0.5,
        ctk_scene::TextAlign::End => slack,
    };
    Rect::new(rect.x + inset, rect.y, width, rect.height)
}

fn top_bar_texts(mounted: &GalleryMountedLayout, scene: &SceneAssembly<LocalHit, u8>) -> Vec<(String, Rect)> {
    let bottom = mounted.spec.top_bar.max_y();
    scene.list.commands.iter()
        .filter_map(|cmd| match cmd { DrawCmd::TextRun(run) if run.rect.max_y() <= bottom => Some((run.text.to_string(), drawn_text(run))), _ => None })
        .collect()
}

fn apart(a: Rect, b: Rect) -> bool {
    let overlap = a.intersect(b);
    overlap.width <= 0.51 || overlap.height <= 0.0
}

fn crosses(ink: Rect, button: Rect) -> bool {
    !apart(ink, button) && (ink.x < button.x - 0.51 || ink.max_x() > button.max_x() + 0.51)
}

fn is_wide(bar: &Bar, theme: &CapyTheme) -> bool {
    let (mounted, scene) = bar.mount_scene(theme);
    let case = format!("{:?} at {:?} rtl={} select={} sidebar={}", bar.language, bar.viewport, bar.rtl, bar.select_mode, bar.sidebar_progress);
    let passive = [GalleryPart::Background, GalleryPart::DragRegion].map(|part| part.key());
    let hits: Vec<Rect> = scene.hits.iter()
        .filter(|(rect, hit)| rect.max_y() <= mounted.spec.top_bar.max_y() && !passive.contains(&hit.part_key))
        .map(|(rect, _)| *rect).collect();
    let texts = top_bar_texts(&mounted, &scene);
    assert_eq!(hits.len(), mounted.bar_parts.len(), "{case}: {:?}", mounted.bar_parts);
    for (i, hit) in hits.iter().enumerate() {
        assert!(hit.width >= 14.0 && hit.x >= 0.0 && hit.max_x() <= bar.viewport[0], "{case}: {hit:?}");
        assert!(hits[i + 1..].iter().all(|other| apart(*hit, *other)), "{case}: {hit:?} overlaps a hit in {hits:?}");
    }
    for (i, (text, ink)) in texts.iter().enumerate() {
        assert!(!hits.iter().any(|hit| crosses(*ink, *hit)), "{case}: {text:?} {ink:?} crosses a button in {hits:?}");
        assert!(texts[i + 1..].iter().all(|(_, other)| apart(*ink, *other)), "{case}: {text:?} {ink:?} is drawn over other text in {texts:?}");
    }
    let has = |part| part_rect(&mounted.bar_parts, part).is_some();
    let (wide, compact) = if bar.select_mode {
        ([GalleryPart::SelectAll, GalleryPart::BulkDuplicate, GalleryPart::BulkUngroup, GalleryPart::BulkMoveToPrimary].map(has), !has(GalleryPart::SelectAll))
    } else {
        ([GalleryPart::Files, GalleryPart::Import, GalleryPart::Files, GalleryPart::Import].map(has), has(GalleryPart::More))
    };
    assert!(!bar.select_mode || has(GalleryPart::BulkMore), "{case}: a selection always has More");
    assert_eq!(wide, [!compact; 4], "{case}: one arrangement at a time: {:?}", mounted.bar_parts);
    if !bar.select_mode && !compact {
        let current = part_rect(&mounted.bar_parts, GalleryPart::Crumb(bar.path.len() as u64 - 1)).unwrap_or_else(|| panic!("{case}: the folder name"));
        assert!(current.width >= crate::metrics::breadcrumb::CURRENT_MIN_WIDTH, "{case}: {current:?}");
    }
    !compact
}

#[test]
fn an_upright_tablet_with_its_sidebar_open_shows_the_whole_folder_name_beside_its_buttons() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for rtl in [false, true] {
            let bar = Bar {
                rtl, viewport: [800.0, 1280.0], sidebar_progress: 1.0, import_menu: true, files_label: Some("All images"), capabilities: NO_WINDOW_CONTROLS,
                ..Bar::desktop(800.0, ROOT)
            };
            assert!(!is_wide(&bar, &theme));
            let (mounted, scene) = bar.mount_scene(&theme);
            let name = part_rect(&mounted.bar_parts, GalleryPart::Crumb(1)).unwrap();
            let run = drawn_button(&scene.list.commands, name).label.expect("the folder name is drawn");
            assert_eq!((run.text.as_ref(), run.color), ("Capy Canvas", theme.palette.text.0));
            assert!(drawn_text(run).width < run.rect.width, "nothing of the name is cut off: {run:?}");
            let parts: Vec<GalleryPart> = mounted.bar_parts.iter().map(|(part, _)| *part).filter(|part| !matches!(part, GalleryPart::Crumb(_))).collect();
            assert_eq!(parts, [GalleryPart::Capy, GalleryPart::NewDrawing, GalleryPart::More, GalleryPart::SelectToggle]);
        }
    }
}

#[test]
fn the_gallery_bar_switches_arrangement_once_and_never_draws_over_itself_at_any_width() {
    use layer_ui::UiLanguage as Language;
    for (theme, rtl) in [(CapyTheme::light_default(), false), (CapyTheme::dark_default(), true)] {
        for language in [Language::English, Language::German, Language::French, Language::BrazilianPortuguese] {
            for (select_mode, path) in [(false, ROOT), (false, STACK), (false, LONG), (true, STACK)] {
                for (sidebar_progress, narrowest) in [(0.0, 480), (1.0, 720)] {
                    for capabilities in [NO_WINDOW_CONTROLS, WindowCapabilities::default()] {
                        let wide = |width: i32| is_wide(
                            &Bar { rtl, language: Some(language), select_mode, sidebar_progress, import_menu: true, capabilities, ..Bar::desktop(width as f32, path) },
                            &theme,
                        );
                        assert!(!wide(narrowest));
                        let (mut compact, mut fits) = (narrowest - 1, 2000);
                        assert!(wide(fits));
                        while fits - compact > 1 {
                            let middle = (compact + fits) / 2;
                            if wide(middle) { fits = middle } else { compact = middle }
                        }
                        for width in (fits - 12).max(narrowest)..fits + 12 {
                            assert_eq!(wide(width), width >= fits, "{language:?} switches once, at {fits}, not at {width}");
                        }
                    }
                }
            }
        }
    }
    let theme = CapyTheme::light_default();
    let sweep: Vec<bool> = (480..1200).map(|width| is_wide(&Bar { language: Some(Language::English), ..Bar::desktop(width as f32, STACK) }, &theme)).collect();
    assert!(!sweep[0] && sweep[sweep.len() - 1] && sweep.is_sorted(), "{sweep:?}");
}

#[test]
fn recently_deleted_keeps_its_one_button_and_bounds_the_path_beside_it() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for &language in layer_ui::localization::SHIPPED_LANGUAGES {
            for (rtl, path) in [(false, ROOT), (true, LONG)] {
                for width in (480..900).step_by(7) {
                    let bar = Bar { rtl, language: Some(language), grid: Grid::EmptyTrash, ..Bar::desktop(width as f32, path) };
                    let (mounted, scene) = bar.mount_scene(&theme);
                    let empty = part_rect(&mounted.bar_parts, GalleryPart::EmptyTrash).unwrap();
                    let shown = mounted.bar_parts.iter().filter(|(part, _)| !matches!(part, GalleryPart::Capy | GalleryPart::Crumb(_) | GalleryPart::WindowControl(_))).count();
                    assert_eq!(shown, 1, "{:?}", mounted.bar_parts);
                    assert_disjoint(&mounted.bar_parts);
                    for (text, ink) in top_bar_texts(&mounted, &scene) {
                        assert!(!crosses(ink, empty), "{language:?} at {width}: {text:?} {ink:?} crosses {empty:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_plain_place_crumb_has_no_part_or_hit_region_while_its_neighbours_stay_buttons() {
    let crumb_hits = |scene: &SceneAssembly<LocalHit, u8>, part: GalleryPart| {
        scene.hits.iter().filter(|(_, hit)| hit.part_key == part.key()).count()
    };
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let (linked, linked_scene) = Bar::desktop(1440.0, STACK).mount_scene(&theme);
        let place = part_rect(&linked.bar_parts, GalleryPart::Crumb(0)).expect("the place crumb is a button");
        assert_eq!(crumb_hits(&linked_scene, GalleryPart::Crumb(0)), 1);

        let (plain, plain_scene) = Bar { plain_place: true, ..Bar::desktop(1440.0, STACK) }.mount_scene(&theme);
        assert!(part_rect(&plain.bar_parts, GalleryPart::Crumb(0)).is_none(), "{:?}", plain.bar_parts);
        assert_eq!(crumb_hits(&plain_scene, GalleryPart::Crumb(0)), 0);
        for neighbour in [GalleryPart::Crumb(1), GalleryPart::Crumb(2)] {
            assert_eq!(part_rect(&plain.bar_parts, neighbour), part_rect(&linked.bar_parts, neighbour));
            assert_eq!(crumb_hits(&plain_scene, neighbour), 1, "{neighbour:?}");
        }
        let centre = [place.x + place.width * 0.5, place.y + place.height * 0.5];
        let owner = plain_scene.hits.hit_test(centre).map(|(_, hit, _)| hit.part_key);
        assert_ne!(owner, Some(GalleryPart::Crumb(0).key()));
    }
}

#[test]
fn sidebar_labels_are_clipped_to_the_panel_while_it_slides() {
    const SIDEBAR_LABELS: [&str; 4] = ["Studies", "Old sketches", "Add folder", "Recently deleted"];
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for progress in [0.02_f32, 0.06, 0.3, 0.7] {
            let (mounted, assembly) = Bar { sidebar_progress: progress, ..Bar::desktop(1440.0, ROOT) }.mount_scene(&theme);
            let panel = mounted.spec.sidebar.expect("sliding sidebar panel");
            let labels: Vec<_> = assembly
                .list
                .commands
                .iter()
                .filter(|cmd| matches!(cmd, DrawCmd::TextRun(run) if SIDEBAR_LABELS.contains(&&*run.text)))
                .collect();
            assert_eq!(labels.len(), SIDEBAR_LABELS.len(), "sidebar labels at {progress}");
            for cmd in labels {
                let visible = cmd
                    .clip()
                    .and_then(|id| assembly.clips.resolved(id, &assembly.transforms))
                    .map_or(mounted.spec.viewport, |(rect, _)| rect);
                assert!(
                    visible.x >= panel.x - 0.01 && visible.max_x() <= panel.max_x() + 0.01,
                    "{cmd:?} shows through {visible:?} outside the sidebar panel {panel:?} at {progress}"
                );
            }
        }
    }
}

#[test]
fn phone_gallery_bar_fits_360_with_large_targets() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for path in [ROOT, STACK, LONG] {
            let mounted = Bar::phone(360.0, path).mount(&theme);
            let parts = &mounted.bar_parts;
            assert_disjoint(parts);
            let centre = centre_y(mounted.spec.top_bar);
            for (part, rect) in parts {
                assert!(rect.x >= 0.0 && rect.max_x() <= 360.0, "{part:?} {rect:?}");
                assert!((centre_y(*rect) - centre).abs() < 0.01, "{part:?} {rect:?}");
                assert_eq!(rect.height, gm::PHONE_TOUCH_TARGET, "{part:?}");
            }
            for part in [GalleryPart::SelectToggle, GalleryPart::More, GalleryPart::NewDrawing] {
                assert!(parts.iter().any(|(p, _)| *p == part), "{part:?} missing from {parts:?}");
            }
            if path == ROOT {
                let capy = part_rect(parts, GalleryPart::Capy).expect("root phone Capy");
                assert!(capy.width > gm::PHONE_TOUCH_TARGET, "root phone Capy covers title: {capy:?}");
                assert!(part_rect(parts, GalleryPart::Folder).is_none(), "root phone merges title into Capy");
            } else {
                assert!(parts.iter().any(|(p, _)| *p == GalleryPart::Back), "{path:?}");
                assert!(parts.iter().any(|(p, _)| *p == GalleryPart::Folder), "{path:?}");
            }
            assert!(mounted.spec.bottom_bar.is_none());
        }
    }
    let selecting = Bar { select_mode: true, ..Bar::phone(360.0, ROOT) }.mount(&CapyTheme::dark_default());
    assert!(selecting.spec.bottom_bar.is_some());
    assert!(!selecting.bar_parts.iter().any(|(p, _)| *p == GalleryPart::More));
}

#[test]
fn drawing_previews_keep_their_aspect_and_sit_centred_on_the_caption_line() {
    for rtl in [false, true] {
        let spec = GalleryLayoutSpec::compute_with_sidebar([1440.0, 900.0], EdgeInsets::default(), 0.0, false, rtl, false, false, false, 3, 0.0);
        let cell = spec.cell_rect_in_viewport(0, 0.0);
        let area = spec.preview_rect_for_cell(cell);
        for (name, aspect) in [("portrait", 1800.0 / 2400.0), ("landscape", 4000.0 / 3000.0), ("wide", 3.0), ("square", 1.0)] {
            let rect = spec.drawing_rect_for_cell(cell, Some(aspect));
            assert!((rect.width / rect.height - aspect).abs() < 1e-3, "{name}: {rect:?}");
            assert!((rect.max_y() - area.max_y()).abs() < 1e-3, "{name} sits on the caption line");
            assert!((rect.x + rect.width * 0.5 - (area.x + area.width * 0.5)).abs() < 1e-3, "{name} is centred in its cell");
            assert!(rect.y >= area.y - 1e-3 && rect.width <= area.width + 1e-3, "{name} fits whole");
            assert!((rect.width - area.width).abs() < 1e-3 || (rect.height - area.height).abs() < 1e-3, "{name} fills one side");
            assert_eq!(spec.slot_paper_rect(0, 0.0, Some(aspect)), rect, "{name}: the hero lands on the preview");
        }
        assert_eq!(spec.drawing_rect_for_cell(cell, None), area);
    }
}

#[test]
fn secondary_bar_buttons_stand_out_from_the_gallery_bar_in_both_themes() {
    use ctk::ButtonCatalog;
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let bar = theme.gallery_tokens().bar_fill;
        let fill = theme.button_style(crate::CapyButton::Secondary, ctk::SurfaceTone::Opaque, ctk::Interaction::NONE).fill;
        let alpha = fill.0[3];
        let lift = (0..3).map(|i| (fill.0[i] - bar.0[i]).abs() * alpha * 255.0).fold(0.0, f32::max);
        assert!(lift >= 10.0, "Select and Import show their fill on the bar (dark: {}, lift {lift:.1})", theme.palette.dark);
    }
}

struct DrawnButton<'a> {
    face: Option<([f32; 4], ctk_scene::Radii, ctk_scene::ShapeKind)>,
    label: Option<&'a ctk_scene::TextRun>,
    icon_tint: Option<[f32; 4]>,
}

fn drawn_button(cmds: &[DrawCmd], rect: Rect) -> DrawnButton<'_> {
    let inside = |r: Rect| r.intersect(rect) == r;
    DrawnButton {
        face: cmds.iter().find_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect: r, radii, shape, fill, .. } if same_rect(*r, rect) && fill[3] > 0.0 => Some((*fill, *radii, *shape)),
            _ => None,
        }),
        label: cmds.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if inside(run.rect) => Some(run),
            _ => None,
        }),
        icon_tint: cmds.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect: r, tint, .. } if inside(*r) => Some(*tint),
            _ => None,
        }),
    }
}

#[test]
fn bar_actions_share_the_bar_button_classes_and_new_is_primary_until_the_chrome_hides() {
    use ctk::ButtonCatalog;
    const DESKTOP: [GalleryPart; 9] = [
        GalleryPart::BulkShare,
        GalleryPart::BulkDuplicate,
        GalleryPart::BulkStack,
        GalleryPart::BulkMoveToPrimary,
        GalleryPart::BulkUngroup,
        GalleryPart::BulkDelete,
        GalleryPart::SelectAll,
        GalleryPart::BulkMore,
        GalleryPart::SelectToggle,
    ];
    const PHONE: [GalleryPart; 5] =
        [GalleryPart::BulkStack, GalleryPart::BulkShare, GalleryPart::BulkDelete, GalleryPart::BulkMore, GalleryPart::SelectToggle];
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let style = |class| theme.button_style(class, ctk::SurfaceTone::Opaque, ctk::Interaction::NONE);
        let (bar, destructive, c) = (style(crate::CapyButton::Secondary), style(crate::CapyButton::Destructive), &theme.palette);
        let ink = |part| match part {
            GalleryPart::BulkDelete => (destructive.fill.0, c.destructive.0),
            GalleryPart::SelectToggle => (c.accent.0, c.accent_fg.0),
            _ => (bar.fill.0, bar.text_color.0),
        };
        let (browsing, scene) = Bar::desktop(1440.0, ROOT).mount_scene(&theme);
        let select_rect = part_rect(&browsing.bar_parts, GalleryPart::SelectToggle).unwrap();
        let select = drawn_button(&scene.list.commands, select_rect);
        let (face, label) = (select.face.expect("Select has a face"), select.label.expect("Select has a label"));
        assert_eq!(face.0, bar.fill.0, "Select is a bar button");
        let line = |run: &ctk_scene::TextRun| (run.rect.y, run.rect.height, run.font_size, run.font_weight, run.baseline);
        let import = drawn_button(&scene.list.commands, part_rect(&browsing.bar_parts, GalleryPart::Import).unwrap());
        assert_eq!((import.face, import.label.map(line)), (Some(face), Some(line(label))));
        let new_rect = part_rect(&browsing.bar_parts, GalleryPart::NewDrawing).unwrap();
        let new = drawn_button(&scene.list.commands, new_rect);
        assert_eq!(
            (new.face, new.icon_tint, new.label.map(|run| (line(run), run.color)), new_rect.height),
            (Some((c.accent.0, face.1, face.2)), Some(c.accent_fg.0), Some((line(label), c.accent_fg.0)), select_rect.height),
            "dark={}: New is the primary bar button with its icon and label",
            c.dark
        );
        let (hidden, scene) = Bar { chrome_hidden: true, ..Bar::desktop(1440.0, ROOT) }.mount_scene(&theme);
        let tile = part_rect(&hidden.bar_parts, GalleryPart::NewDrawing).unwrap();
        let flat = drawn_button(&scene.list.commands, tile);
        assert_eq!(
            (flat.face, flat.label.is_some(), flat.icon_tint.is_some(), [tile.width, tile.height]),
            (None, false, true, [gm::HEADER_SIZE.tile(); 2]),
            "dark={}: with the chrome hidden New is the flat + tile",
            c.dark
        );

        let even = |rects: &[Rect], case: &str| {
            for pair in rects.windows(2) {
                assert_eq!(pair[1].x - pair[0].max_x(), gm::BAR_GAP, "{case}: {pair:?}");
            }
        };
        let (selecting, scene) = Bar { select_mode: true, ..Bar::desktop(1440.0, STACK) }.mount_scene(&theme);
        let rects: Vec<Rect> = DESKTOP
            .iter()
            .map(|&part| part_rect(&selecting.bar_parts, part).unwrap_or_else(|| panic!("{part:?} missing from {:?}", selecting.bar_parts)))
            .collect();
        even(&rects, "desktop");
        for (part, rect) in DESKTOP.into_iter().zip(rects).filter(|(part, _)| *part != GalleryPart::BulkMore) {
            let drawn = drawn_button(&scene.list.commands, rect);
            let case = format!("dark={} desktop {part:?}", c.dark);
            let (fill, fg) = ink(part);
            assert_eq!((drawn.face, rect.height), (Some((fill, face.1, face.2)), select_rect.height), "{case}");
            assert_eq!(drawn.label.map(|run| (line(run), run.color)), Some((line(label), fg)), "{case}");
            assert_eq!(drawn.icon_tint, None, "{case} has no icon");
        }

        for (form, viewport) in [("portrait", [360.0, 780.0]), ("landscape", [780.0, 360.0])] {
            let landscape = viewport[0] > viewport[1];
            let phone = |select_mode, hover| Bar { select_mode, hover, viewport, ..Bar::phone(viewport[0], ROOT) }.mount_scene(&theme);
            let actions = |mounted: &GalleryMountedLayout| if landscape { mounted.bar_parts.clone() } else { mounted.bottom_bar_parts.clone() };
            let (browsing, scene) = phone(false, Some(GalleryPart::More));
            let more_rect = part_rect(&browsing.bar_parts, GalleryPart::More).unwrap();
            let more = drawn_button(&scene.list.commands, more_rect);
            let (more_face, more_tint) = (more.face.expect("a hovered More shows its face"), more.icon_tint.expect("More has an icon"));
            let (mounted, scene) = phone(true, None);
            let parts = actions(&mounted);
            let rects: Vec<Rect> =
                PHONE.iter().map(|&part| part_rect(&parts, part).unwrap_or_else(|| panic!("{form}: {part:?} missing from {parts:?}"))).collect();
            even(&rects[..if landscape { PHONE.len() } else { PHONE.len() - 1 }], form);
            for (part, &rect) in PHONE.into_iter().zip(&rects) {
                let case = format!("dark={} {form} {part:?}", c.dark);
                let drawn = drawn_button(&scene.list.commands, rect);
                assert_eq!((rect.height, centre_y(rect)), (rects[0].height, centre_y(rects[0])), "{case}");
                if part == GalleryPart::SelectToggle {
                    assert_eq!((drawn.face.map(|face| face.0), drawn.label.map(|run| run.color)), (Some(c.accent.0), Some(c.accent_fg.0)), "{case}");
                    continue;
                }
                let tint = if part == GalleryPart::BulkDelete { c.destructive.0 } else { more_tint };
                assert_eq!((drawn.face, drawn.icon_tint, [rect.width, rect.height]), (None, Some(tint), [more_rect.width, more_rect.height]), "{case} is a flat icon button");
                let (hovered, scene) = phone(true, Some(part));
                let rect = part_rect(&actions(&hovered), part).unwrap();
                assert_eq!(drawn_button(&scene.list.commands, rect).face, Some(more_face), "{case} hovers like More");
            }
            let (bar, lead) = if landscape {
                let (hovered, scene) = phone(true, Some(GalleryPart::Capy));
                let capy = part_rect(&hovered.bar_parts, GalleryPart::Capy).unwrap();
                let face = scene.list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, fill, .. } if fill[3] > 0.0 && rect.intersect(capy) == *rect => Some(*rect),
                    _ => None,
                });
                (mounted.spec.top_bar, face.expect("a hovered Capy shows its face").x)
            } else {
                (mounted.spec.bottom_bar.expect("phone portrait selection bar"), rects[0].x)
            };
            assert_eq!(bar.max_x() - rects[PHONE.len() - 1].max_x(), lead - bar.x, "{form}: Done sits as far in as the leading control");
        }
    }
}

#[test]
fn phone_selection_bar_fits_all_actions_at_360px_without_truncating_labels() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let mounted = Bar { select_mode: true, ..Bar::phone(360.0, ROOT) }.mount(&theme);
        let bar = mounted.spec.bottom_bar.expect("phone portrait selection bar");
        let parts = &mounted.bottom_bar_parts;
        assert_disjoint(parts);
        for expected in [
            GalleryPart::BulkStack,
            GalleryPart::BulkShare,
            GalleryPart::BulkDelete,
            GalleryPart::BulkMore,
            GalleryPart::SelectToggle,
        ] {
            let rect = parts
                .iter()
                .find_map(|&(part, rect)| (part == expected).then_some(rect))
                .unwrap_or_else(|| panic!("{expected:?} missing from {parts:?}"));
            assert!(
                rect.x >= bar.x - 0.01
                    && rect.max_x() <= bar.max_x() + 0.01
                    && rect.y >= bar.y - 0.01
                    && rect.max_y() <= bar.max_y() + 0.01,
                "{expected:?} {rect:?} escapes bar {bar:?}"
            );
            assert!(
                rect.width >= crate::metrics::gallery::PHONE_TOUCH_TARGET - 0.01
                    && rect.height >= crate::metrics::gallery::PHONE_TOUCH_TARGET - 0.01,
                "{expected:?} {rect:?} smaller than 44px touch target"
            );
        }
        let done_rect = parts
            .iter()
            .find_map(|&(part, rect)| (part == GalleryPart::SelectToggle).then_some(rect))
            .unwrap();
        assert!(done_rect.width >= 56.0, "Done pill must keep full unclipped width: {done_rect:?}");
    }
}

#[test]
fn gallery_sidebar_layout_has_no_overlap_at_800_1440_and_360_phone_drawer() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for width in [800.0_f32, 1440.0_f32] {
            let closed = Bar { sidebar_progress: 0.0, ..Bar::desktop(width, ROOT) }.mount(&theme);
            let open = Bar { sidebar_progress: 1.0, ..Bar::desktop(width, ROOT) }.mount(&theme);
            assert!(closed.spec.sidebar.is_none());
            let panel = open.spec.sidebar.expect("desktop sidebar panel");
            assert!((panel.width - layer_ui::gallery::SIDEBAR_WIDTH).abs() < 0.5);
            assert!(
                panel.max_x() <= open.spec.scroll_viewport.x + 0.01,
                "sidebar {panel:?} overlaps grid viewport {:?}",
                open.spec.scroll_viewport
            );
            assert!(
                open.spec.scroll_viewport.width < closed.spec.scroll_viewport.width - 200.0,
                "opening sidebar narrows grid smoothly"
            );
            let rows: Vec<_> = open
                .sidebar_parts
                .iter()
                .filter(|(p, _)| !matches!(p, GalleryPart::SidebarReconnect(_)))
                .copied()
                .collect();
            assert_disjoint(&rows);
            for (part, rect) in &open.sidebar_parts {
                assert!(
                    rect.x >= panel.x - 0.01
                        && rect.max_x() <= panel.max_x() + 0.01
                        && rect.y >= panel.y - 0.01
                        && rect.max_y() <= panel.max_y() + 0.01,
                    "{part:?} {rect:?} escapes sidebar {panel:?}"
                );
            }
        }

        let phone_closed = Bar { sidebar_progress: 0.0, ..Bar::phone(360.0, ROOT) }.mount(&theme);
        assert!(phone_closed.spec.sidebar.is_none());
        let phone_open = Bar { sidebar_progress: 1.0, ..Bar::phone(360.0, ROOT) }.mount(&theme);
        let drawer = phone_open.spec.sidebar.expect("phone sidebar drawer");
        assert!(phone_open.spec.sidebar_scrim.is_some());
        assert!(drawer.x >= -0.01 && drawer.max_x() <= 360.01 && drawer.width >= layer_ui::gallery::SIDEBAR_WIDTH - 0.5);
        let phone_rows: Vec<_> = phone_open
            .sidebar_parts
            .iter()
            .filter(|(p, _)| !matches!(p, GalleryPart::SidebarReconnect(_)))
            .copied()
            .collect();
        assert_disjoint(&phone_rows);
    }
}

#[test]
fn phone_rename_error_wraps_without_ellipsis_and_exposes_a11y_label() {
    use accesskit::{Invalid, Node, Role};
    use ctk::TreeBuilder;
    use ctk_scene::{DrawCmd, TextTruncate, TextWrap};
    use crate::components::header::ids::{DRAWING_WORKSPACE_ROOT_NODE_ID, ROOT_NODE_ID};

    CapyTheme::install_ui_font();
    ctk::with_shared_measurer(|m| {
        m.fonts().wait_until_ready();
        m.sync_fonts();
    });

    let err = "That name can\u{2019}t be used for a file.";
    let labels = WindowControlLabels::<Arc<str>> {
        minimize: "Minimize".into(),
        maximize: "Maximize".into(),
        restore: "Restore".into(),
        close: "Close".into(),
    };
    let crumbs = [Crumb { id: 0, label: "Capy Canvas", link: false, actionable: true }];
    let items = [
        GalleryItemSpec::Drawing(GalleryDrawingSpec {
            id: GalleryCardId::from_raw(301),
            title: "Harbor study",
            detail: "2,400 × 1,600",
            a11y_label: "Harbor study",
            preview_texture: None,
            paper_color: None,
            aspect_ratio: Some(1.5),
            status: None,
            in_fallback: false,
            cloud: CloudState::Local,
            selected: false,
            has_import_notes: false,
            importing: false,
        }),
        GalleryItemSpec::Stack(folder("2 drawings", STACK_PATH, Some(picture(None, Some(1.5))), [None; 2])),
    ];

    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for width in [360.0_f32, 390.0_f32] {
            let viewport = [width, 844.0];
            for index in [0usize, 1usize] {
                let mut field = ctk::TextField::new(ctk::TextFieldKind::Text);
                field.open("CON", theme.metrics.typography.body.size, 1.0);
                let pool = StableTransformPool::new();
                let content = GalleryScreenContent {
                    viewport,
                    safe_area: EdgeInsets::default(),
                    keyboard_height: 0.0,
                    phone: true,
                    rtl: false,
                    chrome: WindowChromeState::from_flags(false, false, TiledEdges::default(), WindowCapabilities::default()),
                    window_control_order: WindowControlOrder::RIGHT,
                    window_control_labels: &labels,
                    path: &crumbs,
                    nested: false,
                    zen_icon: "capy-looking-up",
                    back_label: "Back",
                    more_label: "More",
                    new_label: "New",
                    new_drawing_label: "New drawing",
                    is_trash: false,
                    trash_note: None,
                    empty_trash_label: None,
                    empty_trash_enabled: false,
                    select_mode: false,
                    select_label: "Select",
                    files_label: None,
                    done_label: "Done",
                    select_all_label: "Select All",
                    selection_count_label: None,
                    has_selection: false,
                    chrome_progress: 1.0,
                    import_label: "Import",
                    share_label: None,
                    duplicate_label: "Duplicate",
                    stack_label: "Stack",
                    move_to_primary_label: None,
                    ungroup_label: None,
                    delete_label: "Delete",
                    can_share_selection: false,
                    can_duplicate_selection: false,
                    can_stack_selection: false,
                    can_move_selection: false,
                    can_import: true,
                    import_menu: false,
                    can_create: true,
                    can_select: true,
                    save_all: None,
                    banner: None,
                    empty_note: None,
                    hidden_hero_index: None,
                    sidebar_progress: 0.0,
                    sidebar_width: layer_ui::gallery::SIDEBAR_WIDTH,
                    sidebar_items: &[],
                    sidebar_scroll_offset_y: 0.0,
                    sidebar_drop_target: None,
                    items: &items,
                    rename: Some(GalleryRenameSpec { index, field: &field, error: Some(err), label: "Rename" }),
                    drop_target: None,
                    drag_ghost: None,
                    arrangement: None,
                    scroll_key: ScrollAreaKey(1),
                    scroll_offset_y: 0.0,
                    scrollbar_presentation: None,
                    sidebar_scrollbar_presentation: None,
                    scroll_transforms: &pool,
                    a11y_root_label: "Capy Canvas",
                    a11y_grid_label: "Capy Canvas",
                    a11y_busy: false,
                    open_badge: "Open",
                    unsaved_badge: "Unsaved",
                    device_badge: "App storage",
                    cloud_badge: "Not downloaded",
                    downloading_badge: "Downloading…",
                    import_notes_badge: "Import notes",
                    import_progress: None,
                };

                let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.set_accessibility_active(true);
                comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                    let mount = ctx.mount_id(&0).expect("probe mount");
                    let _ = mount_gallery_screen(ctx, 0u8, mount, &theme, &content);
                })));
                let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                {
                    let mut target = assembly.splice_target();
                    comps.build_scene(&(), viewport, 1.0, &mut target);
                }
                let cmds = &assembly.list.commands;

                let run = cmds.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.as_ref() == err => Some(run),
                    _ => None,
                }).expect("rename error TextRun");
                assert_eq!(run.wrap, TextWrap::Word);
                assert_eq!(run.truncate, TextTruncate::None);
                assert_eq!(run.max_lines, None);
                assert!(run.rect.height > gm::RENAME_ERROR_HEIGHT, "wrapped height must exceed single line: {:?}", run.rect);

                let mut tree = TreeBuilder::new(ROOT_NODE_ID, ROOT_NODE_ID);
                tree.push_child(ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, Node::new(Role::GenericContainer));
                let update = comps.build_accessibility(&(), tree, Node::new(Role::Window));
                let err_id = gallery_rename_error_node_id();
                let (_, err_node) = update.nodes.iter().find(|(id, _)| *id == err_id).expect("gallery-rename-error a11y node");
                assert_eq!(err_node.role(), Role::Label);
                assert_eq!(err_node.author_id(), Some("gallery-rename-error"));
                assert_eq!(err_node.label(), Some(err));
                let bounds = err_node.bounds().expect("error a11y bounds");
                assert!((bounds.width() as f32 - run.rect.width).abs() < 1.0);
                assert!((bounds.height() as f32 - run.rect.height).abs() < 1.0);

                let (_, field_node) = update.nodes.iter().find(|(id, _)| *id == GalleryPart::RenameField.node()).expect("rename field node");
                assert_eq!(field_node.invalid(), Some(Invalid::True));
                assert_eq!(field_node.error_message(), Some(err_id));
            }
        }
    }
}

fn part_rect(parts: &[(GalleryPart, Rect)], part: GalleryPart) -> Option<Rect> {
    parts.iter().find_map(|&(p, rect)| (p == part).then_some(rect))
}

fn same_rect(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && (a.width - b.width).abs() < 0.01 && (a.height - b.height).abs() < 0.01
}

fn luminance(c: [f32; 4]) -> f32 {
    let ch = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

fn contrast(fg: [f32; 4], bg: [f32; 4]) -> f32 {
    let (a, b) = (luminance(fg), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let mix = |i: usize| src[i] * src[3] + dst[i] * (1.0 - src[3]);
    [mix(0), mix(1), mix(2), 1.0]
}

#[derive(Debug)]
struct Quad {
    rect: Rect,
    fill: [f32; 4],
}

fn quads(assembly: &SceneAssembly<LocalHit, u8>) -> Vec<Quad> {
    assembly
        .list
        .commands
        .iter()
        .filter_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, fill, .. } => Some(Quad { rect, fill }),
            _ => None,
        })
        .collect()
}

#[test]
fn gallery_capy_button_is_flat_at_rest_whether_the_sidebar_is_open_or_closed() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for bar in [Bar::desktop(1440.0, ROOT), Bar::phone(390.0, ROOT)] {
            for progress in [0.0_f32, 1.0] {
                let (mounted, assembly) = Bar { sidebar_progress: progress, ..bar.clone_shape() }.mount_scene(&theme);
                let capy = part_rect(&mounted.bar_parts, GalleryPart::Capy).expect("Capy button");
                let inside = |r: &Rect| r.x >= capy.x - 0.01 && r.y >= capy.y - 0.01 && r.max_x() <= capy.max_x() + 0.01 && r.max_y() <= capy.max_y() + 0.01;
                for cmd in &assembly.list.commands {
                    match cmd {
                        DrawCmd::GlassPanel { rect, .. } => assert!(!inside(rect), "glass chip behind the Capy at rest: {cmd:?}"),
                        DrawCmd::QuadSdf { rect, fill, border_width, .. } if inside(rect) => {
                            assert!(fill[3] <= 0.001 && *border_width <= 0.001, "Capy shaded at rest with sidebar {progress}: {cmd:?}");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[test]
fn selected_sidebar_row_uses_the_selection_tint_with_readable_text_in_both_themes() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        let (mounted, assembly) = Bar { sidebar_progress: 1.0, ..Bar::desktop(1440.0, ROOT) }.mount_scene(&theme);
        let row = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarEntry(0)).expect("active location row");
        let fill = assembly
            .list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, .. } if same_rect(*rect, row) && fill[3] > 0.0 => Some(*fill),
                _ => None,
            })
            .expect("selected row fill");
        assert_eq!(fill, theme.palette.selection.0, "dark={}", theme.palette.dark);
        let shown = over(tokens.bar_fill.0, fill);
        let title = contrast(tokens.title_color.0, shown);
        let detail = contrast(tokens.detail_color.0, shown);
        assert!(title >= 4.5, "label contrast {title} on the selected row, dark={}", theme.palette.dark);
        assert!(detail >= 3.0, "subtitle contrast {detail} on the selected row, dark={}", theme.palette.dark);
        let text_rect = |text: &str| assembly.list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == text => Some(run.rect),
            _ => None,
        }).expect("sidebar text");
        let count = text_rect("24");
        let subtitle = text_rect("Documents on this device");
        assert!(count.max_y() <= subtitle.y && count.max_x() <= subtitle.max_x());
    }
}

#[test]
fn every_sidebar_row_rounds_its_corners_by_half_the_recently_deleted_row_height() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for hover in [GalleryPart::SidebarEntry(0), GalleryPart::SidebarTrash] {
            let (mounted, assembly) = Bar { sidebar_progress: 1.0, hover: Some(hover), ..Bar::desktop(1440.0, ROOT) }.mount_scene(&theme);
            let trash = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarTrash).expect("Recently deleted row");
            let row = part_rect(&mounted.sidebar_parts, hover).expect("sidebar row");
            let radii = assembly.list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, radii, .. } if same_rect(*rect, row) && fill[3] > 0.0 => Some(*radii),
                _ => None,
            }).expect("row fill");
            assert_eq!(radii, ctk_scene::Radii::uniform(trash.height * 0.5), "{hover:?} dark={}", theme.palette.dark);
        }
    }
}

#[test]
fn gallery_bar_draws_no_window_controls_where_the_host_cannot_close_the_window() {
    let browser = WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false };
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let mounted = Bar { capabilities: browser, ..Bar::desktop(1440.0, ROOT) }.mount(&theme);
        assert!(!mounted.bar_parts.iter().any(|(p, _)| matches!(p, GalleryPart::WindowControl(_))), "{:?}", mounted.bar_parts);
        let new = part_rect(&mounted.bar_parts, GalleryPart::NewDrawing).expect("New button");
        assert_eq!(new.max_x(), mounted.spec.top_bar.max_x() - gm::HEADER_SIZE.item_gap());
    }
}

#[test]
fn collapsing_a_location_hides_its_folders_and_the_whole_row_is_the_caret_target() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for bar in [Bar::desktop(1440.0, ROOT), Bar::phone(390.0, ROOT)] {
            let hovered = |expanded| Bar { sidebar_progress: 1.0, sidebar_expanded: expanded, hover: Some(GalleryPart::SidebarEntry(0)), ..bar.clone_shape() };
            for expanded in [true, false] {
                let (mounted, scene) = hovered(expanded).mount_scene(&theme);
                let (location, caret) = sidebar_caret(&mounted, &scene);
                let centre = [caret.x + caret.width * 0.5, caret.y + caret.height * 0.5];
                let owners: Vec<_> = mounted.sidebar_parts.iter().filter(|(_, rect)| rect.contains(centre)).map(|(part, _)| *part).collect();
                assert_eq!(owners, [GalleryPart::SidebarEntry(0)], "the caret belongs to its row");
                let hit = scene.hits.hit_test(centre).map(|(_, hit, _)| hit.part_key);
                assert_eq!(hit, Some(GalleryPart::SidebarEntry(0).key()), "a press on the caret is the row's press");
                let circles: Vec<_> = quads(&scene).into_iter()
                    .filter(|q| q.rect.contains(centre) && q.rect.intersect(location) == q.rect && !same_rect(q.rect, location))
                    .collect();
                assert!(circles.is_empty(), "hovering the caret lights the row, not a circle of its own: {circles:?}");
                let rest = Bar { hover: None, ..hovered(expanded) }.mount_scene(&theme).1;
                let lit = |scene: &SceneAssembly<LocalHit, u8>| quads(scene).into_iter().find(|q| same_rect(q.rect, location)).map(|q| q.fill);
                assert_ne!(lit(&scene), lit(&rest), "hovering over the caret highlights the row");
            }
            let open = Bar { sidebar_progress: 1.0, sidebar_expanded: true, ..bar.clone_shape() }.mount(&theme);
            let closed = Bar { sidebar_progress: 1.0, sidebar_expanded: false, ..bar.clone_shape() }.mount(&theme);
            assert!(part_rect(&open.sidebar_parts, GalleryPart::SidebarEntry(1)).is_some());
            assert!(part_rect(&closed.sidebar_parts, GalleryPart::SidebarEntry(1)).is_none(), "{:?}", closed.sidebar_parts);
            let next_open = part_rect(&open.sidebar_parts, GalleryPart::SidebarEntry(2)).unwrap();
            let next_closed = part_rect(&closed.sidebar_parts, GalleryPart::SidebarEntry(2)).unwrap();
            assert!(next_closed.y < next_open.y, "the next location moves up when the folders hide");
        }
    }
}

fn sidebar_caret(mounted: &GalleryMountedLayout, scene: &SceneAssembly<LocalHit, u8>) -> (Rect, Rect) {
    let location = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarEntry(0)).expect("location row");
    let caret = scene.list.commands.iter().rev()
        .find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, .. } if rect.intersect(location) == *rect => Some(*rect),
            _ => None,
        })
        .expect("location caret");
    (location, caret)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Points {
    Left,
    Right,
    Down,
}

#[derive(Debug)]
struct CaretInk {
    width: f32,
    height: f32,
    offset: [f32; 2],
    points: Points,
}

fn sidebar_caret_ink(bar: Bar, theme: &CapyTheme) -> CaretInk {
    const SUPERSAMPLE: f32 = 8.0;
    let (mounted, scene) = bar.mount_scene(theme);
    let (_, caret) = sidebar_caret(&mounted, &scene);
    let (rect, rotation, icon) = scene.list.commands.iter()
        .find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, rotation, icon, .. } if same_rect(*rect, caret) => Some((*rect, *rotation, *icon)),
            _ => None,
        })
        .expect("location caret");
    let svg = crate::capy_icons().svg_for_id(icon).expect("caret glyph").replace("currentColor", "#ffffff");
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).unwrap();
    let side = (rect.width * SUPERSAMPLE).round() as u32;
    let scale = side as f32 / tree.size().width();
    let pivot = [side as f32 * 0.5; 2];
    let [cos, sin] = rotation.vector([1.0, 0.0]);
    let [tx, ty] = rotation.about([0.0, 0.0], pivot);
    let turn = resvg::tiny_skia::Transform::from_row(scale * cos, scale * sin, -scale * sin, scale * cos, tx, ty);
    let mut pixels = resvg::tiny_skia::Pixmap::new(side, side).unwrap();
    resvg::render(&tree, turn, &mut pixels.as_mut());
    let inked = |x: u32, y: u32| pixels.pixel(x, y).is_some_and(|p| p.alpha() >= 128);
    let ink: Vec<(u32, u32)> = (0..side).flat_map(|y| (0..side).map(move |x| (x, y))).filter(|&(x, y)| inked(x, y)).collect();
    let (x0, x1) = (ink.iter().map(|p| p.0).min().unwrap(), ink.iter().map(|p| p.0).max().unwrap() + 1);
    let (y0, y1) = (ink.iter().map(|p| p.1).min().unwrap(), ink.iter().map(|p| p.1).max().unwrap() + 1);
    let (mid_x, mid_y) = ((x0 + x1) / 2, (y0 + y1) / 2);
    let points = match (inked(x0, mid_y), inked(x1 - 1, mid_y), inked(mid_x, y1 - 1)) {
        (true, false, false) => Points::Left,
        (false, true, false) => Points::Right,
        (false, false, true) => Points::Down,
        edges => panic!("caret has no single tip: {edges:?}"),
    };
    let px = |v: u32| v as f32 / SUPERSAMPLE;
    CaretInk {
        width: px(x1 - x0),
        height: px(y1 - y0),
        offset: [(px(x0) + px(x1) - rect.width) * 0.5, (px(y0) + px(y1) - rect.height) * 0.5],
        points,
    }
}

#[test]
fn sidebar_caret_keeps_one_size_and_centre_as_it_turns() {
    let theme = CapyTheme::light_default();
    let bar = || Bar { sidebar_progress: 1.0, ..Bar::desktop(1440.0, ROOT) };
    let collapsed = sidebar_caret_ink(Bar { sidebar_expanded: false, ..bar() }, &theme);
    let expanded = sidebar_caret_ink(Bar { sidebar_expanded: true, ..bar() }, &theme);
    let mirrored = sidebar_caret_ink(Bar { sidebar_expanded: false, rtl: true, ..bar() }, &theme);
    assert_eq!([collapsed.points, expanded.points, mirrored.points], [Points::Right, Points::Down, Points::Left]);
    let near = |a: f32, b: f32| (a - b).abs() <= 0.25;
    for (turned, across, along) in [(&expanded, expanded.height, expanded.width), (&mirrored, mirrored.width, mirrored.height)] {
        assert!(near(across, collapsed.width) && near(along, collapsed.height), "{turned:?} differs in size from {collapsed:?}");
    }
    for caret in [&collapsed, &expanded, &mirrored] {
        assert!(near(caret.offset[0], 0.0) && near(caret.offset[1], 0.0), "caret ink is off the disc centre: {caret:?}");
    }
}

#[test]
fn add_folder_follows_the_last_row_and_sticks_to_the_list_bottom_only_on_overflow() {
    let theme = CapyTheme::light_default();
    let few = Bar { sidebar_progress: 1.0, ..Bar::desktop(1440.0, ROOT) }.mount(&theme);
    let last_row = part_rect(&few.sidebar_parts, GalleryPart::SidebarEntry(2)).expect("last location row");
    let add = part_rect(&few.sidebar_parts, GalleryPart::SidebarAddFolder).expect("Add folder");
    let trash = part_rect(&few.sidebar_parts, GalleryPart::SidebarTrash).expect("Recently deleted");
    assert!((add.y - last_row.max_y() - 4.0).abs() < 0.01, "Add folder sits right under {last_row:?}: {add:?}");
    assert!(trash.y - add.max_y() > 200.0, "Add folder leaves the bottom to Recently deleted: {add:?} {trash:?}");

    let many = Bar { sidebar_progress: 1.0, sidebar_folders: 40, ..Bar::desktop(1440.0, ROOT) };
    let top = many.clone_shape().mount(&theme);
    let bottom = Bar { sidebar_scroll_y: 1.0e6, ..many.clone_shape() }.mount(&theme);
    let panel = top.spec.sidebar.unwrap();
    let last = GalleryPart::SidebarEntry(41);
    let stuck = part_rect(&top.sidebar_parts, GalleryPart::SidebarAddFolder).expect("Add folder stays visible");
    for mounted in [&top, &bottom] {
        let add = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarAddFolder).unwrap();
        let trash = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarTrash).unwrap();
        assert_eq!(add, stuck, "Add folder pins to the list bottom while the folders scroll");
        assert!(add.max_y() < trash.y && trash.max_y() <= panel.max_y());
        let listed = mounted.sidebar_parts.iter().filter(|(p, _)| matches!(p, GalleryPart::SidebarEntry(id) if *id != UNSAVED_ROW));
        assert!(listed.clone().all(|(_, r)| r.y >= panel.y && r.max_y() < add.y), "no row target hides under Add folder");
    }
    assert!(part_rect(&top.sidebar_parts, last).is_none(), "the last row starts below the list");
    let last_bottom = part_rect(&bottom.sidebar_parts, last).expect("scrolling to the end shows the last row");
    assert!((stuck.y - last_bottom.max_y() - 4.0).abs() < 0.01, "at the end Add folder follows the last row: {last_bottom:?} {stuck:?}");
    assert!(part_rect(&bottom.sidebar_parts, GalleryPart::SidebarEntry(0)).is_none(), "the first row scrolls away");
}

#[test]
fn sidebar_scrollbar_reserves_add_folder_band_through_final_offset() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let base = Bar {
            sidebar_progress: 1.0,
            sidebar_folders: 40,
            sidebar_scrollbar: Some(ctk::widget::ScrollbarPresentation::Always),
            ..Bar::desktop(1440.0, ROOT)
        };
        let (top_m, _) = base.clone_shape().mount_scene(&theme);
        let top_track = top_m.sidebar_scrollbar_track.expect("overflowing sidebar scrollbar");
        let max_scroll = top_track.max_offset;
        assert!(max_scroll > 50.0, "expected overflowing sidebar scroll range");
        let add = part_rect(&top_m.sidebar_parts, GalleryPart::SidebarAddFolder).expect("Add folder");
        let add_band_top = add.y - 8.0;

        for scroll_y in [0.0, (max_scroll - 1.0).max(0.0), max_scroll] {
            let (mounted, asm) = Bar { sidebar_scroll_y: scroll_y, ..base.clone_shape() }.mount_scene(&theme);
            let track = mounted.sidebar_scrollbar_track.expect("sidebar scrollbar track");
            let thumb = track.thumb(scroll_y);
            assert_eq!(track.trough, top_track.trough, "scroll_y={scroll_y}: scrollbar trough must not jump when stuck flips");
            assert!(
                track.trough.max_y() <= add_band_top + 0.01,
                "scroll_y={scroll_y}: scrollbar trough bottom {} enters Add folder band ({add_band_top})",
                track.trough.max_y(),
            );
            assert!(
                thumb.max_y() <= add_band_top + 0.01,
                "scroll_y={scroll_y}: scrollbar thumb bottom {} enters Add folder band ({add_band_top})",
                thumb.max_y(),
            );
            let painted_thumb = asm.list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, .. }
                    if (rect.x - thumb.x).abs() < 0.5 && (rect.width - thumb.width).abs() < 0.5 && rect.height >= 10.0 => Some(*rect),
                _ => None,
            }).expect("painted sidebar scrollbar thumb");
            assert!(
                painted_thumb.max_y() <= add_band_top + 0.01,
                "scroll_y={scroll_y}: painted thumb bottom {} enters Add folder band ({add_band_top})",
                painted_thumb.max_y(),
            );
        }
    }
}

#[test]
fn the_desktop_sidebar_is_a_full_height_nav_column_beside_a_drawings_side_bar_with_no_lines_at_rest_or_while_the_grid_scrolls() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let dark = theme.palette.dark;
        let tokens = theme.gallery_tokens();
        let gray_below = |levels: f32| luminance(tokens.background.0.map(|v| v - levels / 255.0));
        assert!(luminance(tokens.sidebar_fill.0) <= gray_below(7.5), "dark={dark}: the sidebar sits a clear step below the drawings' ground");
        assert!(tokens.sidebar_fill.0[2] - tokens.sidebar_fill.0[0] > tokens.background.0[2] - tokens.background.0[0], "dark={dark}: the sidebar is cooler");
        let separator = ctk::SeparatorCatalog::separator_style(&theme, crate::CapySeparator::Border, ctk::SurfaceTone::Opaque);
        let thin = |q: &&Quad| q.rect.width.min(q.rect.height) <= separator.thickness + 0.01 && [tokens.bar_border.0, separator.color.0].contains(&q.fill);
        for rtl in [false, true] {
            for order in [WindowControlOrder::RIGHT, WindowControlOrder::LEFT] {
                for (sidebar_progress, select_mode) in [(1.0, false), (1.0, true), (0.0, false)] {
                    let shape = Bar { grid: Grid::Tiles, viewport: [1440.0, 420.0], rtl, order, sidebar_progress, select_mode, ..Bar::desktop(1440.0, ROOT) };
                    let case = format!("dark={dark} rtl={rtl} order={order:?} sidebar={sidebar_progress} select={select_mode}");
                    let (mounted, assembly) = shape.mount_scene(&theme);
                    let spec = mounted.spec;
                    let bar = spec.top_bar;
                    let band = Rect::new(0.0, 0.0, 1440.0, bar.height);
                    let strip = spec.sidebar.map(|column| Rect::new(column.x, 0.0, column.width, bar.height));
                    match spec.sidebar {
                        Some(column) => {
                            assert!(column.y == 0.0 && column.height == 420.0 && (column.x == 0.0) != rtl, "{case}: a full-height column on the leading side: {column:?}");
                            let edge = if rtl { column.x } else { column.max_x() };
                            assert!(bar.y == 0.0 && (if rtl { bar.x == 0.0 && bar.max_x() == edge } else { bar.x == edge && bar.max_x() == 1440.0 }), "{case}: the bar starts at the sidebar's edge: {bar:?} {column:?}");
                            let nav = |rect: Rect| quads(&assembly).iter().any(|q| same_rect(q.rect, rect) && q.fill == tokens.sidebar_fill.0);
                            assert!(nav(strip.unwrap()) && nav(Rect::new(column.x, bar.height, column.width, column.height - bar.height)), "{case}: the column has the sidebar tone");
                        }
                        None => assert!(same_rect(bar, band) && strip.is_none(), "{case}: the bar spans the window: {bar:?}"),
                    }
                    let drawn = quads(&assembly);
                    assert!(drawn.iter().any(|q| same_rect(q.rect, Rect::new(0.0, 0.0, 1440.0, 420.0)) && q.fill == tokens.background.0), "{case}: the drawings' ground");
                    assert!(!drawn.iter().any(|q| same_rect(q.rect.union(bar), q.rect) && q.fill != tokens.background.0 && q.rect.height < 420.0), "{case}: the bar shows the drawings' ground");
                    let in_strip = |r: Rect| strip.is_some_and(|s| same_rect(s.union(r), s));
                    let in_bar = |r: Rect| same_rect(bar.union(r), bar);
                    let capy = part_rect(&mounted.bar_parts, GalleryPart::Capy).unwrap();
                    assert!(if strip.is_some() { in_strip(capy) } else { in_bar(capy) }, "{case}: Capy {capy:?}");
                    for (part, rect) in &mounted.bar_parts {
                        let leading = (rect.x + rect.width * 0.5 < 720.0) != rtl;
                        let expected_strip = strip.is_some() && (*part == GalleryPart::Capy || matches!(part, GalleryPart::WindowControl(_)) && leading);
                        assert!(if expected_strip { in_strip(*rect) } else { in_bar(*rect) }, "{case}: {part:?} {rect:?} strip={strip:?} bar={bar:?}");
                    }
                    assert!(mounted.bar_parts.iter().any(|(part, _)| *part == if select_mode { GalleryPart::SelectToggle } else { GalleryPart::NewDrawing }), "{case}");
                    let mid_y = bar.height * 0.5;
                    let free = |x: &f32| mounted.bar_parts.iter().all(|(_, rect)| !rect.contains([*x, mid_y]));
                    let gap_x = (0..).map(|i| bar.x + bar.width * 0.5 + i as f32 * 8.0).take_while(|x| *x < bar.max_x()).find(free).expect("an empty stretch of bar");
                    let mut empty = vec![[gap_x, mid_y]];
                    if let Some(strip) = strip {
                        empty.push([if rtl { strip.x + 4.0 } else { strip.max_x() - 4.0 }, mid_y]);
                    }
                    for point in empty {
                        assert!(mounted.bar_parts.iter().all(|(_, rect)| !rect.contains(point)), "{case}: {point:?} is empty");
                        assert!(assembly.hits.caption_at(point, &[], None), "{case}: the empty band at {point:?} moves the window");
                    }
                    assert!(!assembly.hits.caption_at([capy.x + capy.width * 0.5, capy.y + capy.height * 0.5], &[], None), "{case}: Capy is not caption");
                    let reach = strip.map_or(band, |s| s.union(band));
                    let column = spec.sidebar.unwrap_or(band);
                    let lines_in = |scene: &SceneAssembly<LocalHit, u8>| -> Vec<Rect> {
                        quads(scene).into_iter().filter(|q| thin(&q) && !(q.rect.intersect(reach).is_empty() && q.rect.intersect(column).is_empty())).map(|q| q.rect).collect()
                    };
                    let at_rest = lines_in(&assembly);
                    assert!(at_rest.is_empty(), "{case}: no lines at rest: {at_rest:?}");
                    let scrolled = Bar { scroll_y: 120.0, ..shape.clone_shape() }.mount_scene(&theme).1;
                    let under = lines_in(&scrolled);
                    assert!(under.is_empty(), "{case}: no lines under the bar while scrolled: {under:?}");
                }
            }
        }
    }
}

#[test]
fn a_drawing_without_a_preview_has_the_tile_edge_in_both_themes() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let edge = theme.gallery_tokens().tile_edge;
        let (mounted, assembly) = Bar::desktop(1440.0, ROOT).mount_scene(&theme);
        let &(_, _, preview) = mounted.item_rects.first().expect("a drawing tile");
        assert!(
            assembly.list.commands.iter().any(|cmd| matches!(cmd,
                DrawCmd::QuadSdf { rect, border_color, border_width, .. }
                    if same_rect(*rect, preview) && *border_color == edge.color.0 && (*border_width - edge.width).abs() < 1e-3)),
            "dark={}: the plain tile is outlined like an empty folder",
            theme.palette.dark
        );
    }
}

#[test]
fn gallery_background_sits_just_below_the_bars_and_above_loading_previews_in_both_themes() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        let [ground, bars, loading] = [tokens.background, tokens.bar_fill, tokens.preview_placeholder].map(|c| luminance(c.0));
        assert!(loading < ground && ground < bars, "dark={} placeholder {loading} < ground {ground} < bars {bars}", theme.palette.dark);
        if !theme.palette.dark {
            assert!(contrast(tokens.preview_paper.0, tokens.background.0) >= 1.2, "white paper keeps its edge");
        }
    }
}

#[derive(Debug)]
struct Picture {
    at: usize,
    rect: Rect,
    degrees: f32,
    texture: u64,
    tint: [f32; 4],
}

fn pictures(assembly: &SceneAssembly<LocalHit, u8>) -> Vec<Picture> {
    assembly
        .list
        .commands
        .iter()
        .enumerate()
        .filter_map(|(at, cmd)| match *cmd {
            DrawCmd::Image { rect, rotation, texture_id, tint, .. } => {
                let [cos, sin] = rotation.vector([1.0, 0.0]);
                Some(Picture { at, rect, degrees: sin.atan2(cos).to_degrees(), texture: texture_id, tint })
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_folder_turns_its_next_two_pictures_or_two_blank_sheets_left_and_right_about_its_upright_centred_cover() {
    let [least, most] = gm::STACK_TILT_DEGREES;
    assert!(2.0 <= least && least < most && most <= 5.0, "a gentle tilt that still shows: {least}..{most}");
    let folders = tiles_folders();
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        let ground = luminance(tokens.background.0);
        let [front_tint, back_tint] = tokens.stack_sheet_fills.map(|c| luminance(c.0));
        assert!(
            front_tint > back_tint && back_tint > ground,
            "dark={}: sheets are raised above the surface and the front one stands out more: {front_tint} {back_tint} {ground}",
            theme.palette.dark
        );
        let edge = tokens.tile_edge.width * 2.0;
        let mut tilts = Vec::new();
        for bar in [Bar::desktop(1440.0, ROOT), Bar::phone(390.0, ROOT)] {
            let (mounted, assembly) = Bar { grid: Grid::Tiles, ..bar.clone_shape() }.mount_scene(&theme);
            let pictures = pictures(&assembly);
            for (index, stack) in folders.iter().enumerate() {
                let &(_, cell, cover) = mounted.item_rects.iter().find(|(i, _, _)| *i == index).expect("folder tile");
                let layers = stack_tile::stack_layers(&mounted.spec, cell, stack);
                assert!(same_rect(layers.cover, cover), "folder {index}: {layers:?} vs {cover:?}");
                let area = mounted.spec.preview_rect_for_cell(cell);
                let full = fit_drawing_rect(area, stack.cover_aspect());
                let inset = |a: f32, b: f32| (a - b * gm::STACK_FRONT_SCALE).abs() < 0.01;
                assert!(inset(cover.width, full.width) && inset(cover.height, full.height), "folder {index}: the cover is inset inside the preview: {cover:?} {full:?}");
                let cards: Vec<_> = layers.behind.into_iter().flatten().collect();
                let turned = |card: &stack_tile::StackCard| ctk_scene::Rotation::degrees(card.degrees).bounds(card.rect);
                let reach = cards.iter().map(turned).fold(cover, Rect::union);
                let middle = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
                let [[x, y], [cx, cy]] = [middle(reach), middle(area)];
                assert!((x - cx).abs() < 0.5 && (y - cy).abs() < 0.5, "folder {index}: the stack sits centred in the preview: {reach:?} {area:?}");
                assert!(same_rect(area.union(reach), area), "folder {index}: the stack stays inside the preview: {reach:?} {area:?}");
                for card in &cards {
                    let size = card.degrees.abs();
                    assert!(size >= least - 1e-4 && size <= most + 1e-4, "a gentle tilt: {card:?}");
                    assert!((card.rect.width - cover.width).abs() < 0.01 && (card.rect.height - cover.height).abs() < 0.01, "cards behind are the cover's size: {card:?}");
                    let reach = turned(card);
                    let beside = if card.degrees < 0.0 { reach.x < cover.x } else { reach.max_x() > cover.max_x() };
                    assert!(beside && reach.y < cover.y && reach.max_y() > cover.max_y(), "its corners show on its side, above and below the cover: {reach:?} {cover:?}");
                    tilts.push(card.degrees);
                }
                let tilted: Vec<_> = pictures.iter().filter(|p| p.degrees != 0.0 && p.rect.intersect(cell).width > 0.0).collect();
                let layers_of = |card: stack_tile::StackCard| tilted.iter().filter(move |p| (p.degrees - card.degrees).abs() < 1e-3);
                let looks = |card| layers_of(card).map(|p| (p.rect.width.round(), p.texture, p.tint)).collect::<Vec<_>>();
                let blank = |card: stack_tile::StackCard, fill: ctk_scene::Color| {
                    vec![
                        (card.rect.width.round(), ctk_scene::WHITE_TEXTURE, tokens.tile_edge.color.0),
                        ((card.rect.width - edge).round(), ctk_scene::WHITE_TEXTURE, fill.0),
                    ]
                };
                let Some(cover_texture) = stack.cover_texture() else {
                    let [left, right] = cards[..] else { panic!("folder {index}: an empty folder keeps two blank sheets behind its cover: {cards:?}") };
                    assert!(left.degrees < 0.0 && right.degrees > 0.0, "one sheet turns left, the other right: {cards:?}");
                    assert_eq!(looks(left), blank(left, tokens.stack_sheet_fills[0]), "the sheet just behind the cover is blank inside a hairline");
                    assert_eq!(looks(right), blank(right, tokens.stack_sheet_fills[1]), "the sheet at the back is blank inside a hairline");
                    continue;
                };
                let front = pictures.iter().find(|p| p.texture == cover_texture).expect("the cover picture");
                assert!(front.degrees == 0.0 && same_rect(front.rect, cover), "folder {index}: the cover stands upright on the cover rect: {front:?}");
                let [left, right] = cards[..] else {
                    assert!(tilted.is_empty() && cards.is_empty(), "one picture is one card");
                    continue;
                };
                assert!(left.degrees < 0.0 && right.degrees > 0.0, "one tilts left, the other right: {cards:?}");
                assert!([left, right].into_iter().all(|card| layers_of(card).all(|p| p.at < front.at)), "the cover is drawn over the cards behind it");
                assert!(layers_of(right).all(|p| layers_of(left).all(|q| p.at < q.at)), "back to front");
                assert_eq!(
                    looks(left),
                    [
                        (left.rect.width.round(), ctk_scene::WHITE_TEXTURE, tokens.tile_edge.color.0),
                        ((left.rect.width - edge).round(), ctk_scene::WHITE_TEXTURE, tokens.preview_placeholder.0),
                        ((left.rect.width - edge).round(), 15, [1.0; 4]),
                    ],
                    "the card just behind the cover shows its picture inside a hairline"
                );
                assert_eq!(looks(right), blank(right, tokens.blank_card_fill), "a card whose picture is still loading shows the card colour");
            }
        }
        let half = tilts.len() / 2;
        assert_eq!(tilts[..half], tilts[half..], "desktop and phone tilt a folder's cards the same way");
    }
    let mounted = Bar { grid: Grid::Tiles, ..Bar::desktop(1440.0, ROOT) }.mount_scene(&CapyTheme::light_default()).0;
    let &(_, cell, _) = mounted.item_rects.iter().find(|(i, _, _)| *i == 2).expect("folder tile");
    let two = [Some(picture(Some(15), Some(0.75))), Some(picture(Some(16), Some(1.0)))];
    let angles = |path, behind| {
        stack_tile::stack_layers(&mounted.spec, cell, &folder("", path, Some(picture(Some(12), Some(1.5))), behind)).behind.map(|card| card.map(|card| card.degrees))
    };
    assert_eq!(angles("Sketchbook", two), angles("Sketchbook", two), "the same folder always looks the same");
    let [sketchbook, beach] = ["Sketchbook", "Holiday/Beach"].map(|path| angles(path, two).map(Option::unwrap));
    assert!(sketchbook.iter().zip(beach).all(|(a, b)| (a - b).abs() >= 0.5), "each card of another folder leans differently: {sketchbook:?} {beach:?}");
    let [Some(single), None] = angles("Sketchbook", [two[0], None]) else { panic!("two pictures show one card behind") };
    assert!(single <= -least && single >= -most, "the single card behind tilts a bit to one side: {single}");
}

#[test]
fn every_gallery_tile_and_the_open_flight_share_the_panel_corner() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        let corner = theme.metrics.radius.surface;
        assert_eq!(tokens.card_radius, corner);
        assert_eq!(theme.metrics.motion.shared_element().corner_radius, corner, "the open flight starts on the tile's corner");
        for bar in [Bar::desktop(1440.0, ROOT), Bar::phone(390.0, ROOT)] {
            let (mounted, assembly) = Bar { grid: Grid::Tiles, ..bar.clone_shape() }.mount_scene(&theme);
            let mut images = 0;
            for cmd in &assembly.list.commands {
                if let DrawCmd::Image { rotation, radii, .. } = cmd
                    && *rotation != ctk_scene::Rotation::IDENTITY
                {
                    let inner = corner - tokens.tile_edge.width;
                    assert!([corner, inner].map(ctk_scene::Radii::uniform).contains(radii), "a card behind a cover has the panel corner: {cmd:?}");
                    continue;
                }
                if let DrawCmd::Image { texture_id, rect, .. } = cmd {
                    let (clip, radii) = cmd
                        .clip()
                        .and_then(|id| assembly.clips.resolved(id, &assembly.transforms))
                        .unwrap_or_else(|| panic!("image {texture_id} is clipped"));
                    assert!(same_rect(clip, *rect), "image {texture_id} clipped to its tile: {clip:?} {rect:?}");
                    assert_eq!(radii, ctk_scene::Radii::uniform(corner), "image {texture_id} corners");
                    images += 1;
                }
            }
            assert_eq!(images, 4, "every preview is drawn");
            for &(index, _, preview) in &mounted.item_rects {
                let mut drawn = 0;
                for cmd in &assembly.list.commands {
                    let DrawCmd::QuadSdf { rect, radii, shape, .. } = cmd else { continue };
                    if !same_rect(*rect, preview) {
                        continue;
                    }
                    let clip = cmd.clip().and_then(|id| assembly.clips.resolved(id, &assembly.transforms));
                    let shown = match clip {
                        Some((clip, clip_radii)) if same_rect(clip, preview) && *radii == ctk_scene::Radii::uniform(0.0) => clip_radii,
                        _ => *radii,
                    };
                    assert_eq!((shown, *shape), (ctk_scene::Radii::uniform(corner), ctk_scene::ShapeKind::Squircle), "tile {index} corners: {cmd:?}");
                    drawn += 1;
                }
                assert!(drawn > 0, "tile {index} is drawn");
            }
        }
    }
}

#[test]
fn an_empty_recently_deleted_shows_one_muted_centred_line_and_nothing_else() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        for bar in [Bar::desktop(1440.0, ROOT), Bar::phone(390.0, ROOT)] {
            let (mounted, assembly) = Bar { grid: Grid::EmptyTrash, ..bar.clone_shape() }.mount_scene(&theme);
            let notes = assembly.list.commands.iter().filter(|cmd| matches!(cmd, DrawCmd::TextRun(run) if &*run.text == TRASH_NOTE)).count();
            assert_eq!(notes, 1, "the Recently deleted note shows once, at the top");
            let grid = mounted.spec.scroll_viewport;
            let inside = |r: &Rect| r.intersect(grid).width > 0.01 && r.intersect(grid).height > 0.01;
            let shown: Vec<_> = assembly
                .list
                .commands
                .iter()
                .filter(|cmd| match cmd {
                    DrawCmd::TextRun(run) => inside(&run.rect),
                    DrawCmd::Icon { rect, .. } | DrawCmd::Image { rect, .. } => inside(rect),
                    DrawCmd::QuadSdf { rect, fill, border_width, .. } => {
                        inside(rect) && !same_rect(*rect, grid) && (fill[3] > 0.0 || *border_width > 0.0) && rect.width < grid.width
                    }
                    _ => false,
                })
                .collect();
            assert_eq!(shown.len(), 1, "only the note: {shown:?}");
            let DrawCmd::TextRun(run) = shown[0] else { panic!("{shown:?}") };
            assert_eq!(&*run.text, "No drawings");
            assert_eq!(run.color, tokens.detail_color.0);
            assert!((centre_y(run.rect) - centre_y(grid)).abs() < 1.0, "{:?} centred in {grid:?}", run.rect);
            assert!((run.rect.x + run.rect.width * 0.5 - (grid.x + grid.width * 0.5)).abs() < 1.0);
            assert_eq!(run.align, ctk_scene::TextAlign::Center);
        }
    }
}

#[test]
fn capy_and_new_are_matching_flat_squircles_inset_alike_from_the_bar_ends() {
    let browser = WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false };
    let tile = gm::HEADER_SIZE.tile();
    let zone = |hit: Rect| Rect::new(hit.x + (hit.width - tile) * 0.5, hit.y + (hit.height - tile) * 0.5, tile, tile);
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for bar in [Bar { capabilities: browser, ..Bar::desktop(1440.0, ROOT) }, Bar::phone(390.0, ROOT)] {
            for chrome_hidden in [false, true] {
                if !(bar.phone || chrome_hidden) {
                    continue;
                }
                let mounted = Bar { chrome_hidden, ..bar.clone_shape() }.mount(&theme);
                let top = mounted.spec.top_bar;
                let capy = part_rect(&mounted.bar_parts, GalleryPart::Capy).expect("Capy");
                let new = part_rect(&mounted.bar_parts, GalleryPart::NewDrawing).expect("+ New");
                if bar.phone {
                    assert_eq!(capy.height, new.height, "phone=true {capy:?} {new:?}");
                    assert!(capy.width > new.width, "phone=true {capy:?} {new:?}");
                } else {
                    assert_eq!((capy.width, capy.height), (new.width, new.height), "phone=false {capy:?} {new:?}");
                }
                assert!(((capy.x - top.x) - (top.max_x() - new.max_x())).abs() < 0.01, "phone={} {capy:?} {new:?} in {top:?}", bar.phone);
                let capy_zone = if bar.phone {
                    let lead_inset = (new.width - tile) * 0.5;
                    Rect::new(capy.x + lead_inset, capy.y + (capy.height - tile) * 0.5, capy.width - lead_inset, tile)
                } else {
                    zone(capy)
                };
                for (part, expected_zone) in [(GalleryPart::Capy, capy_zone), (GalleryPart::NewDrawing, zone(new))] {
                    let (_, hovered) = Bar { chrome_hidden, hover: Some(part), ..bar.clone_shape() }.mount_scene(&theme);
                    let shaded = hovered.list.commands.iter().find_map(|cmd| match cmd {
                        DrawCmd::QuadSdf { rect, shape, radii, fill, .. } if same_rect(*rect, expected_zone) && fill[3] > 0.0 => Some((*shape, *radii)),
                        _ => None,
                    });
                    assert_eq!(
                        shaded,
                        Some((ctk_scene::ShapeKind::Squircle, ctk_scene::Radii::uniform(theme.metrics.radius.control))),
                        "phone={} dark={}: hovering {part:?} shades a squircle",
                        bar.phone,
                        theme.palette.dark
                    );
                }
            }
        }
        let mounted = Bar { chrome_hidden: true, ..Bar::desktop(1440.0, ROOT) }.mount(&theme);
        let rect = |part| part_rect(&mounted.bar_parts, part).unwrap();
        let new = rect(GalleryPart::NewDrawing);
        let minimize = rect(GalleryPart::WindowControl(WindowControlButton::Minimize));
        let maximize = rect(GalleryPart::WindowControl(WindowControlButton::Maximize));
        assert_eq!(minimize.x - new.max_x(), maximize.x - minimize.max_x(), "+ sits one control spacing before {minimize:?}, {new:?}");
    }
}

#[test]
fn a_divider_parts_the_bar_actions_from_the_window_controls_only_while_both_show() {
    let browser = WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false };
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let (m, c) = (&theme.metrics, &theme.palette);
        let ink = c.text.with_alpha(c.text.0[3] * m.header_divider_alpha).0;
        for (select_mode, chrome_hidden, capabilities) in [
            (false, false, WindowCapabilities::default()),
            (true, false, WindowCapabilities::default()),
            (true, true, WindowCapabilities::default()),
            (false, true, WindowCapabilities::default()),
            (false, false, browser),
        ] {
            let bar = Bar { select_mode, chrome_hidden, capabilities, ..Bar::desktop(1440.0, ROOT) };
            let (mounted, scene) = bar.mount_scene(&theme);
            let top = mounted.spec.top_bar;
            let dividers: Vec<Rect> = scene
                .list
                .commands
                .iter()
                .filter_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, fill, .. } if *fill == ink && rect.width == m.spacing.separator && rect.intersect(top) == *rect => Some(*rect),
                    _ => None,
                })
                .collect();
            let case = format!("dark={} select={select_mode} hidden={chrome_hidden} controls={}", c.dark, capabilities.close);
            let minimize = part_rect(&mounted.bar_parts, GalleryPart::WindowControl(WindowControlButton::Minimize));
            let Some(minimize) = minimize.filter(|_| !chrome_hidden || select_mode) else {
                assert_eq!(dividers, Vec::<Rect>::new(), "{case}: no divider");
                continue;
            };
            let action = part_rect(&mounted.bar_parts, if select_mode { GalleryPart::SelectToggle } else { GalleryPart::NewDrawing }).unwrap();
            let close = part_rect(&mounted.bar_parts, GalleryPart::WindowControl(WindowControlButton::Close)).unwrap();
            let style = theme.window_controls_style(CapyWindowControl::Flat, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::default());
            let [divider] = dividers[..] else { panic!("{case}: one divider, got {dividers:?}") };
            let edge_gap = top.max_x() - style.disc(close).max_x();
            assert_eq!(divider.x - action.max_x(), edge_gap, "{case}: {action:?} {divider:?}");
            assert_eq!(style.disc(minimize).x - divider.max_x(), edge_gap, "{case}: {divider:?} {minimize:?}");
            assert_eq!(divider.height, gm::HEADER_SIZE.tile() - 2.0 * m.header_divider_inset, "{case}");
            assert!((centre_y(divider) - centre_y(minimize)).abs() < 0.01, "{case}");
        }
    }
}

#[test]
fn hiding_the_chrome_leaves_a_bare_bar_with_only_the_capy_new_and_window_controls() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let (mounted, assembly) = Bar { chrome_hidden: true, ..Bar::desktop(1440.0, STACK) }.mount_scene(&theme);
        let kept = |p: &GalleryPart| matches!(p, GalleryPart::Capy | GalleryPart::NewDrawing | GalleryPart::WindowControl(_));
        assert!(mounted.bar_parts.iter().all(|(p, _)| kept(p)), "{:?}", mounted.bar_parts);
        assert_eq!(mounted.bar_parts.iter().filter(|(p, _)| matches!(p, GalleryPart::WindowControl(_))).count(), 3);
        let bar_fill = theme.gallery_tokens().bar_fill.0;
        assert!(
            !assembly.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, fill, .. } if same_rect(*rect, mounted.spec.top_bar) && *fill == bar_fill)),
            "dark={}: the hidden chrome leaves no bar behind the Capy and +",
            theme.palette.dark
        );
        let selecting = Bar { chrome_hidden: true, select_mode: true, ..Bar::desktop(1440.0, STACK) }.mount(&theme);
        assert!(selecting.bar_parts.iter().any(|(p, _)| *p == GalleryPart::SelectToggle), "Done stays reachable while selecting");
    }
}

fn paint_view_header(theme: &CapyTheme, chrome: WindowChromeState, viewport: [f32; 2], hover: Option<WindowControlButton>,
) -> SceneAssembly<LocalHit, u8> {
    use crate::components::header::{HeaderModel, mounted};
    let mut header = layer_ui::HeaderLayout::for_platform(layer_ui::Platform::Gtk);
    header.size = gm::HEADER_SIZE;
    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let model = || HeaderModel { header: &header, loc: &loc, tabs: &[], workspaces: &[], platform: layer_ui::Platform::Gtk,
        insets: [0.0; 3], fullscreen: false, gallery_available: true, editing: false, has_options: false };
    let frame = mounted::HeaderPaintFrame { viewport, theme: *theme, chrome, zen_effect: ctk_scene::EffectId::ROOT,
        want_inventory: false, system_status: Default::default(), window_control_order: WindowControlOrder::RIGHT };
    let geometry = model().resolve(viewport[0], chrome, &theme.metrics, None, frame.window_control_order);
    let build = |hover: Option<LocalHit>| {
        let content = mounted::HeaderContent { geometry: &geometry, model: model(), unsaved_mark: None, drag: None, edit_drag: None, canvas_info: true, tools: &[], header_offers: None,
            color_pair: None, active_workspace: None, workspace_fallback: layer_ui::MessageId::WORKSPACE_WORKSPACES, workspace_ready: true,
            settings_open: false, zen_mode: false, zen_icon: "capy-looking-up", drawer: None, fixed_settings: false, zen_hidden: false, open_menu: None };
        let mut content = Some(content);
        let mut mounted_at = None;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_hover(hover.map(|hit| (0u8, hit)));
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            let mount = ctx.mount_id(&0).expect("probe mount");
            mounted_at = Some(mount);
            if let Some(content) = content.take() {
                mounted::mount_header(ctx, 0u8, mount, &frame, Some(content));
            }
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), viewport, 1.0, &mut target);
        drop(comps);
        (assembly, mounted_at.expect("header mounted"))
    };
    let (assembly, mount) = build(None);
    match hover {
        Some(button) => build(Some(LocalHit { mount, local: ctk::LocalHitId(0), part_key: mounted::HeaderPart::WindowControl(button).part_key() })).0,
        None => assembly,
    }
}

#[test]
fn an_unfocused_window_dims_the_gallery_and_paint_view_headers_as_its_desktop_does() {
    use crate::theme::Backdrop;
    let hovered = WindowControlButton::Close;
    for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for platform in layer_ui::Platform::ALL {
            let theme = base.with_backdrop(Backdrop::for_window(platform, ctk::WindowControlShape::Disc, false));
            let (text, idle_glyph) = (theme.palette.text.0, theme.palette.text.with_alpha(0.36).0);
            let windows = platform == layer_ui::Platform::Windows;
            let (opacity, idle, hovered_glyph) = match platform {
                layer_ui::Platform::Gtk | layer_ui::Platform::Mac => (0.5, text, text),
                layer_ui::Platform::Windows => (1.0, idle_glyph, [1.0; 4]),
                _ => (1.0, text, text),
            };
            let conventions = ctk::WindowConventions {
                controls: if windows { ctk::WindowControlShape::Caption } else { ctk::WindowControlShape::Disc },
                ..Default::default()
            };
            let bar = Bar { conventions, hover: Some(GalleryPart::WindowControl(hovered)), ..Bar::desktop(1440.0, ROOT) };
            let (gallery, mut gallery_scene) = bar.mount_scene(&theme);
            let chrome = WindowChromeState::from_flags(false, false, TiledEdges::default(), bar.capabilities).with_conventions(conventions);
            let mut paint = paint_view_header(&theme, chrome, bar.viewport, Some(hovered));
            for (name, scene) in [("gallery", &mut gallery_scene), ("paint view", &mut paint)] {
                scene.effects.resolve();
                for (part, rect) in &gallery.bar_parts {
                    let want_tint = match part {
                        GalleryPart::WindowControl(button) if *button == hovered => hovered_glyph,
                        GalleryPart::WindowControl(_) => idle,
                        _ => continue,
                    };
                    let case = format!("{platform:?} dark={} {name} {part:?}", theme.palette.dark);
                    let (tint, effect) = scene.list.commands.iter().find_map(|cmd| match cmd {
                        DrawCmd::Icon { rect: icon, tint, effect, .. } if icon.intersect(*rect) == *icon => Some((*tint, *effect)),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{case}: no glyph"));
                    assert_eq!(tint, want_tint, "{case}");
                    assert!((scene.effects.effective_opacity(effect) - opacity).abs() < 1e-4, "{case}: {}", scene.effects.effective_opacity(effect));
                }
                let capy = gallery.bar_parts.iter().find(|(part, _)| *part == GalleryPart::Capy).map(|(_, rect)| *rect).expect("capy");
                let capy_effect = scene.list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::Icon { rect, effect, .. } if rect.intersect(capy) == *rect => Some(*effect),
                    _ => None,
                }).expect("capy glyph");
                assert!((scene.effects.effective_opacity(capy_effect) - opacity).abs() < 1e-4, "{platform:?} {name}: Capy");
            }
        }
    }
}

#[test]
fn kde_breeze_buttons_draw_breeze_glyphs_on_the_header_with_breeze_hover_circles() {
    use ctk::SurfaceCatalog;
    let conventions = ctk::WindowConventions { corner_radius: ctk::BREEZE_WINDOW_CORNER_RADIUS, controls: ctk::WindowControlShape::Breeze, outline: true };
    let names = |button| match button {
        WindowControlButton::Minimize => "window-breeze-minimize", WindowControlButton::Maximize => "window-breeze-maximize", WindowControlButton::Close => "window-breeze-close",
    };
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let backing = theme.surface_style(crate::theme::CapySurface::HeaderBar, ctk::SurfaceTone::Opaque).tint.with_alpha(1.0).0;
        for hover in [None, Some(WindowControlButton::Maximize), Some(WindowControlButton::Close)] {
            let bar = Bar { conventions, hover: hover.map(GalleryPart::WindowControl), ..Bar::desktop(1440.0, ROOT) };
            let (gallery, gallery_scene) = bar.mount_scene(&theme);
            let chrome = WindowChromeState::from_flags(false, false, TiledEdges::default(), bar.capabilities).with_conventions(conventions);
            let paint = paint_view_header(&theme, chrome, bar.viewport, hover);
            let case = format!("dark={} hover={hover:?}", theme.palette.dark);
            let controls: Vec<_> = gallery.bar_parts.iter().filter_map(|(part, rect)| match part {
                GalleryPart::WindowControl(button) => Some((*button, *rect)),
                _ => None,
            }).collect();
            assert_eq!(controls.len(), 3, "{case}");
            assert!(controls.windows(2).all(|pair| (pair[1].1.x - pair[0].1.x - 24.0).abs() < 1e-3), "{case}: Breeze spaces its buttons 24 px apart");
            for (button, rect) in &controls {
                for (scene, view) in [(&gallery_scene.list.commands, "gallery"), (&paint.list.commands, "paint view")] {
                    let (icon_rect, icon, tint) = scene.iter().find_map(|cmd| match cmd {
                        DrawCmd::Icon { rect: icon_rect, icon, tint, .. } if icon_rect.intersect(*rect) == *icon_rect => Some((*icon_rect, *icon, *tint)),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{case} {view}: {button:?} has no glyph"));
                    assert_eq!(icon, ctk_scene::IconId::from_static(names(*button)), "{case} {view}");
                    assert_eq!([icon_rect.width, icon_rect.height], [18.0, 18.0], "{case} {view}");
                    let circle = scene.iter().find_map(|cmd| match cmd {
                        DrawCmd::QuadSdf { rect: quad, fill, shape: ctk_scene::ShapeKind::Circle, .. } if same_rect(*quad, icon_rect) && fill[3] > 0.0 => Some(*fill),
                        _ => None,
                    });
                    match hover {
                        Some(hovered) if hovered == *button => {
                            let want = if *button == WindowControlButton::Close { [0xFF as f32 / 255.0, 0x98 as f32 / 255.0, 0xA2 as f32 / 255.0, 1.0] } else { theme.palette.text.0 };
                            assert_eq!(circle, Some(want), "{case} {view}: {button:?} hover circle");
                            assert_eq!(tint, backing, "{case} {view}: the glyph takes the header colour on the circle");
                        }
                        _ => {
                            assert_eq!(circle, None, "{case} {view}: {button:?} has no circle at rest");
                            assert_eq!(tint, theme.palette.text.0, "{case} {view}: {button:?}");
                        }
                    }
                }
            }
            let group = controls.iter().map(|(_, rect)| *rect).reduce(Rect::union).unwrap();
            assert!(paint.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if same_rect(*rect, group))),
                "{case}: the paint view backs its Breeze buttons with the header surface");
        }
        let inactive = crate::theme::Backdrop::for_window(layer_ui::Platform::Gtk, ctk::WindowControlShape::Breeze, false);
        assert_eq!(inactive, crate::theme::Backdrop::Active, "KDE fades nothing in an inactive window");
    }
}

#[test]
fn windows_caption_buttons_fill_the_top_corner_with_windows_glyphs_in_the_gallery_and_paint_view() {
    use crate::components::header::mounted::HeaderPart;
    let conventions = ctk::WindowConventions { corner_radius: 8.0, controls: ctk::WindowControlShape::Caption, outline: false };
    let glyph = |name: &str| ctk_scene::IconId::from_static(match name {
        "min" => "window-caption-minimize", "max" => "window-caption-maximize", _ => "window-caption-close",
    });
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for hover in [None, Some(WindowControlButton::Minimize), Some(WindowControlButton::Close)] {
            let bar = Bar { conventions, hover: hover.map(GalleryPart::WindowControl), ..Bar::desktop(1440.0, ROOT) };
            let (gallery, gallery_scene) = bar.mount_scene(&theme);
            let chrome = WindowChromeState::from_flags(false, false, TiledEdges::default(), bar.capabilities).with_conventions(conventions);
            let paint = paint_view_header(&theme, chrome, bar.viewport, hover);
            let case = format!("dark={} hover={hover:?}", theme.palette.dark);
            let height = (gm::HEADER_SIZE.tile() + 2.0 * gm::HEADER_SIZE.item_gap()).min(ctk::CAPTION_BUTTON_MAX_HEIGHT);
            let controls: Vec<_> = gallery.bar_parts.iter().filter_map(|(part, rect)| match part {
                GalleryPart::WindowControl(button) => Some((*button, *rect)),
                _ => None,
            }).collect();
            let expected: Vec<_> = [(WindowControlButton::Minimize, 3.0, "min"), (WindowControlButton::Maximize, 2.0, "max"), (WindowControlButton::Close, 1.0, "close")]
                .map(|(button, from_right, name)| (button, Rect::new(1440.0 - 46.0 * from_right, 0.0, 46.0, height), name)).to_vec();
            assert_eq!(controls, expected.iter().map(|(b, r, _)| (*b, *r)).collect::<Vec<_>>(), "{case}");
            for (button, rect, name) in &expected {
                let (_, hit, paint_rect) = paint.hits.hit_test([rect.x + 23.0, rect.y + height * 0.5]).unwrap_or_else(|| panic!("{case}: {button:?}"));
                assert_eq!(hit.part_key, HeaderPart::WindowControl(*button).part_key(), "{case}: {button:?}");
                assert!(same_rect(paint_rect, *rect), "{case}: {button:?} paint view {paint_rect:?}");
                for (scene, view) in [(&gallery_scene.list.commands, "gallery"), (&paint.list.commands, "paint view")] {
                    let (icon_rect, icon, tint) = scene.iter().find_map(|cmd| match cmd {
                        DrawCmd::Icon { rect: icon_rect, icon, tint, .. } if icon_rect.intersect(*rect) == *icon_rect => Some((*icon_rect, *icon, *tint)),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{case} {view}: {button:?} has no glyph"));
                    assert_eq!(icon, glyph(name), "{case} {view}");
                    assert_eq!([icon_rect.width, icon_rect.height], [16.0, 16.0], "{case} {view}");
                    let fill = scene.iter().find_map(|cmd| match cmd {
                        DrawCmd::QuadSdf { rect: quad, fill, shape, .. } if same_rect(*quad, *rect) => Some((*fill, *shape)),
                        _ => None,
                    });
                    match hover {
                        Some(hovered) if hovered == *button && hovered == WindowControlButton::Close => {
                            assert_eq!(fill.map(|(fill, _)| fill), Some([0xC4 as f32 / 255.0, 0x2B as f32 / 255.0, 0x1C as f32 / 255.0, 1.0]), "{case} {view}");
                            assert_eq!(tint, [1.0; 4], "{case} {view}: white glyph on red");
                        }
                        Some(hovered) if hovered == *button => {
                            let (fill, shape) = fill.unwrap_or_else(|| panic!("{case} {view}: no hover fill"));
                            assert_ne!(shape, ctk_scene::ShapeKind::Circle, "{case} {view}");
                            assert!(fill[3] > 0.0 && fill[3] < 0.1, "{case} {view}: subtle hover {fill:?}");
                        }
                        _ => assert_eq!(tint, theme.palette.text.0, "{case} {view}: {button:?}"),
                    }
                }
            }
            let group = Rect::new(1440.0 - 138.0, 0.0, 138.0, height);
            assert!(paint.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if same_rect(*rect, group))),
                "{case}: the paint view backs its caption buttons with the header surface");
            let dividers = gallery_scene.list.commands.iter().filter(|cmd| matches!(cmd,
                DrawCmd::QuadSdf { rect, .. } if rect.width == theme.metrics.spacing.separator && rect.max_x() <= group.x)).count();
            assert_eq!(dividers, 0, "{case}: no divider before caption buttons");
        }
    }
}

fn drawn_within(cmds: &[DrawCmd], area: Rect) -> Vec<String> {
    let inside = |rect: Rect| rect.intersect(area) == rect;
    cmds.iter()
        .filter_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, radii, shape, .. } if inside(*rect) => Some(format!("disc {rect:?} {radii:?} {shape:?}")),
            DrawCmd::StrokeQuad { rect, .. } if inside(*rect) => Some(format!("ring {rect:?}")),
            DrawCmd::Icon { rect, icon, tint, .. } if inside(*rect) => Some(format!("glyph {rect:?} {icon:?} {tint:?}")),
            _ => None,
        })
        .collect()
}

fn icon_within(cmds: &[DrawCmd], area: Rect) -> Option<(Rect, ctk_scene::IconId)> {
    cmds.iter().find_map(|cmd| match cmd {
        DrawCmd::Icon { rect, icon, .. } if rect.intersect(area) == *rect => Some((*rect, *icon)),
        _ => None,
    })
}

#[test]
fn gallery_and_paint_view_put_the_capy_and_window_controls_at_the_same_rects_with_the_same_glyphs() {
    use crate::components::header::mounted::HeaderPart;
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for hover in [None, Some(WindowControlButton::Minimize), Some(WindowControlButton::Maximize), Some(WindowControlButton::Close)] {
            let bar = Bar { hover: hover.map(GalleryPart::WindowControl), ..Bar::desktop(1440.0, ROOT) };
            let (gallery, gallery_scene) = bar.mount_scene(&theme);
            let chrome = WindowChromeState::from_flags(false, false, TiledEdges::default(), bar.capabilities);
            let paint = paint_view_header(&theme, chrome, bar.viewport, hover);
            let case = format!("dark={} hover={hover:?}", theme.palette.dark);
            let mut controls = 0;
            for (part, rect) in &gallery.bar_parts {
                let expected = match part {
                    GalleryPart::WindowControl(button) => HeaderPart::WindowControl(*button),
                    GalleryPart::Capy => HeaderPart::ZenButton,
                    _ => continue,
                };
                let centre = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let (_, hit, paint_rect) = paint.hits.hit_test(centre).unwrap_or_else(|| panic!("{case}: nothing at {part:?} {rect:?}"));
                assert_eq!(hit.part_key, expected.part_key(), "{case}: {part:?} {rect:?} lands on another paint view part");
                assert!(same_rect(paint_rect, *rect), "{case}: {part:?} gallery {rect:?} paint view {paint_rect:?}");
                if *part == GalleryPart::Capy {
                    assert_eq!(icon_within(&gallery_scene.list.commands, *rect), icon_within(&paint.list.commands, paint_rect), "{case}: Capy glyph");
                    continue;
                }
                controls += 1;
                let [ours, theirs] = [&gallery_scene.list.commands, &paint.list.commands].map(|cmds| drawn_within(cmds, *rect)
                    .into_iter().filter(|cmd| !cmd.starts_with("disc")).collect::<Vec<_>>());
                assert!(!ours.is_empty(), "{case}: {part:?} draws nothing");
                assert_eq!(ours, theirs, "{case}: {part:?}");
            }
            assert_eq!(controls, 3, "{case}");
        }
    }
}

#[test]
fn transition_hero_targets_full_visible_window_extent_without_exterior_strips() {
    let theme = CapyTheme::light_default();
    let viewport = [1400.0, 900.0];
    let vp_rect = Rect::from_size(viewport);
    let work = Rect::new(334.0, 90.0, 770.0, 804.0);
    let mut cam = layer_ui::Camera::new([2000, 1500], [1400, 900]);
    cam.zoom *= 3.0;
    cam.center_on([1000.0, 750.0]);
    let bounds = canvas_hero_bounds(work, viewport, 1.0, Some([2000, 1500]), Some(&cam));
    let paper = bounds.paper_rect.expect("upright camera yields paper rect");
    assert_eq!(bounds.clip_rect, paper.intersect(vp_rect), "hero targets full visible window extent, not work-area opening");
    assert!(bounds.clip_rect.max_x() > work.max_x() && bounds.clip_rect.x < work.x);

    fn run_paint(
        viewport: [f32; 2],
        f: impl FnMut(&mut PaintCtx<'_, LocalHit, u8>),
    ) -> SceneAssembly<LocalHit, u8> {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(Some(f)));
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), viewport, 1.0, &mut target);
        drop(comps);
        assembly
    }

    let backdrop = run_paint(viewport, |ctx| paint_transition_backdrop(ctx, &theme, viewport));
    assert!(backdrop.list.commands.iter().all(|cmd| !matches!(cmd, DrawCmd::Image { .. })), "backdrop draws surround only");

    let images = TransitionHeroImages {
        whole: Some(77),
        canvas_bounds: Some(bounds),
        progress: 0.0,
        doc_aspect: Some(2000.0 / 1500.0),
    };
    let landed_hero = run_paint(viewport, |ctx| {
        paint_transition_hero(ctx, &theme, bounds.clip_rect, 0.0, images, Some(ctk_scene::Color::WHITE));
    });
    let (tex, hero_rect, uv) = landed_hero.list.commands.iter().find_map(|cmd| match *cmd {
        DrawCmd::Image { rect, uv, texture_id, .. } => Some((texture_id, rect, uv)),
        _ => None,
    }).expect("hero image draw");
    assert_eq!(tex, 77);
    assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
    assert!((hero_rect.x - paper.x).abs() < 1.0e-2 && (hero_rect.y - paper.y).abs() < 1.0e-2);
    assert!((hero_rect.width - paper.width).abs() < 1.0e-2 && (hero_rect.height - paper.height).abs() < 1.0e-2);

    let mut rot_cam = cam;
    rot_cam.rotation = 0.4;
    rot_cam.center_on([1000.0, 750.0]);
    let rot_bounds = canvas_hero_bounds(work, viewport, 1.0, Some([2000, 1500]), Some(&rot_cam));
    assert_eq!(rot_bounds.paper_rect, None);
    assert_eq!(rot_bounds.clip_rect, vp_rect);
    let rot_images = TransitionHeroImages {
        whole: Some(88),
        canvas_bounds: Some(rot_bounds),
        progress: 0.0,
        doc_aspect: None,
    };
    let rotated_hero = run_paint(viewport, |ctx| {
        paint_transition_hero(ctx, &theme, rot_bounds.clip_rect, 0.0, rot_images, None);
    });
    let rot_img = rotated_hero.list.commands.iter().find_map(|cmd| match *cmd {
        DrawCmd::Image { rect, uv, texture_id, .. } => Some((texture_id, rect, uv)),
        _ => None,
    });
    assert_eq!(rot_img, Some((88, vp_rect, [0.0, 0.0, 1.0, 1.0])));
}

#[test]
fn gallery_press_shrinks_drawing_stack_and_importable_pictures_and_badges_while_captions_stay_fixed() {
    let theme = CapyTheme::dark_default();
    let viewport = [1280.0_f32, 720.0_f32];
    let items = [
        GalleryItemSpec::Drawing(GalleryDrawingSpec {
            id: GalleryCardId::from_raw(11), title: "Alpha", detail: "1,000 × 1,000", a11y_label: "Alpha",
            preview_texture: Some(501), paper_color: None, aspect_ratio: Some(1.0), status: Some(GalleryStatus::Open), in_fallback: false,
            cloud: CloudState::Local, selected: true, has_import_notes: true, importing: false,
        }),
        GalleryItemSpec::Stack(GalleryStackSpec {
            id: GalleryCardId::from_raw(22).unwrap(), title: "Folder", detail: "2 drawings", a11y_label: "Folder", path: "Folder",
            cover: Some(picture(Some(502), Some(1.0))), behind: [Some(picture(Some(503), Some(1.0))), None],
            status: Some(GalleryStatus::Open), in_fallback: false, selected: false,
        }),
        GalleryItemSpec::Importable(GalleryImportableSpec {
            id: GalleryCardId::from_raw(33), title: "Photo.png", badge: "PNG", a11y_label: "Photo.png",
            icon: "layer-image-symbolic", preview_texture: Some(504), aspect_ratio: Some(1.0),
        }),
    ];
    let wc = WindowControlLabels { minimize: "Min".into(), maximize: "Max".into(), restore: "Res".into(), close: "Close".into() };
    let crumbs = [Crumb { id: 0, label: "Capy", link: false, actionable: false }];
    let pool = StableTransformPool::new();
    let content = GalleryScreenContent {
        viewport, safe_area: EdgeInsets::default(), keyboard_height: 0.0, phone: false, rtl: false,
        chrome: WindowChromeState::default(), window_control_order: WindowControlOrder::default(),
        window_control_labels: &wc, path: &crumbs, nested: false, zen_icon: "capy-looking-up",
        back_label: "Back", more_label: "More", new_label: "New", new_drawing_label: "New",
        is_trash: false, trash_note: None, empty_trash_label: None, empty_trash_enabled: false,
        select_mode: true, select_label: "Select", files_label: None, done_label: "Done",
        select_all_label: "All", selection_count_label: Some("1"), has_selection: true, chrome_progress: 1.0,
        import_label: "Import", share_label: None, duplicate_label: "Dup", stack_label: "Stack",
        move_to_primary_label: None, ungroup_label: None, delete_label: "Del",
        can_share_selection: false, can_duplicate_selection: false, can_stack_selection: false, can_move_selection: false, can_import: false, import_menu: false,
        can_create: false, can_select: false, save_all: None, banner: None, import_progress: None, empty_note: None,
        hidden_hero_index: None, sidebar_progress: 0.0, sidebar_width: 0.0, sidebar_items: &[],
        sidebar_scroll_offset_y: 0.0, sidebar_drop_target: None, items: &items, rename: None,
        drop_target: None, drag_ghost: None, arrangement: None, scroll_key: ScrollAreaKey(1),
        scroll_offset_y: 0.0, scrollbar_presentation: None, sidebar_scrollbar_presentation: None,
        scroll_transforms: &pool, a11y_root_label: "Gallery", a11y_grid_label: "Grid", a11y_busy: false,
        open_badge: "Open", unsaved_badge: "Unsaved", device_badge: "Device", cloud_badge: "Cloud", downloading_badge: "DL",
        import_notes_badge: "Notes",
    };

    struct GalleryProbe<'a> {
        theme: &'a CapyTheme,
        content: &'a GalleryScreenContent<'a>,
        last: std::cell::RefCell<Option<GalleryMountedLayout>>,
    }
    impl Component for GalleryProbe<'_> {
        type Key = u8;
        type Target = LocalHit;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 0 }
        fn can_reuse(&self) -> bool { false }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, LocalHit, u8>) {
            let mount = ctx.mount_id(&0).unwrap();
            let (_, layout) = mount_gallery_screen(ctx, 0u8, mount, self.theme, self.content);
            *self.last.borrow_mut() = Some(layout);
        }
        fn handle(&mut self, _: &mut (), _: Option<&ctk::RoutedHit<LocalHit, u8>>, _: Rect, input: ctk::ComponentInput<'_, LocalHit, u8>) -> ctk::Update<()> {
            match input {
                ctk::ComponentInput::Pointer(ev, _) => ctk::button_pointer_update(ev, ctk::Update::consumed),
                _ => ctk::Update::ignored(),
            }
        }
    }

    let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(GalleryProbe { theme: &theme, content: &content, last: std::cell::RefCell::new(None) });
    let mut damage = ctk::PodDamageTracker::new();
    let mut motion = ctk::CompositorMotionState::new();
    let mut build = |comps: &mut Components<GalleryProbe<'_>>, now_ns: u64| {
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_selected(&(), (viewport, 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
        let (scene, hits) = assembly.finalize(viewport, 1, true, now_ns, &mut damage, &mut motion);
        (scene, hits, motion.declared_scales().to_vec())
    };

    let (_, hits, rest_scales) = build(&mut comps, 0);
    assert!(rest_scales.is_empty());
    let rest_rects: Vec<_> = comps.get(&0).unwrap().last.borrow().as_ref().unwrap().item_rects.clone();

    let mut now = 10_000_000u64;
    for (index, tex, badge, caption) in [
        (0usize, 501u64, "Open", "Alpha"),
        (1usize, 502u64, "Open", "Folder"),
        (2usize, 504u64, "PNG", "Photo.png"),
    ] {
        let r = rest_rects[index].2;
        let pt = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, pt, viewport, now);
        let _ = comps.route_pointer(&mut (), &hits, down);
        let (scene, _, scales) = build(&mut comps, now);
        assert_eq!(scales.len(), 1);
        let decl = scales[0];
        assert!(decl.target < 1.0 && decl.target >= theme.press().depth);
        let img_tx = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Image { texture_id, transform, .. } if *texture_id == tex => Some(*transform),
            _ => None,
        }).unwrap();
        assert_eq!(img_tx, decl.transform, "tile {index} image must use press transform");
        let badge_tx = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == badge && run.transform == decl.transform => Some(run.transform),
            _ => None,
        });
        assert_eq!(badge_tx, Some(decl.transform), "tile {index} badge must move with picture");
        let cap_tx = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == caption => Some(run.transform),
            _ => None,
        }).unwrap();
        assert_ne!(cap_tx, decl.transform, "tile {index} caption must stay unscaled");
        assert_eq!(scene.transforms.world_scale(cap_tx), [1.0, 1.0]);
        assert_eq!(comps.get(&0).unwrap().last.borrow().as_ref().unwrap().item_rects[index], rest_rects[index]);
        now += 20_000_000;
        let up = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, pt, viewport, now);
        let _ = comps.route_pointer(&mut (), &hits, up);
        let (_, _, returning) = build(&mut comps, now);
        assert_eq!(returning.len(), 1);
        assert_eq!(returning[0].target, 1.0);
        now += 600_000_000;
        let (_, _, settled) = build(&mut comps, now);
        assert!(settled.is_empty());
        now += 10_000_000;
    }

    let hidden_content = GalleryScreenContent { hidden_hero_index: Some(0), ..content };
    let mut hidden_comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    hidden_comps.push(GalleryProbe { theme: &theme, content: &hidden_content, last: std::cell::RefCell::new(None) });
    let (_, hidden_hits, _) = build(&mut hidden_comps, now);
    let r0 = rest_rects[0].2;
    let down0 = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, [r0.x + r0.width * 0.5, r0.y + r0.height * 0.5], viewport, now + 10_000_000);
    let _ = hidden_comps.route_pointer(&mut (), &hidden_hits, down0);
    let (hidden_scene, _, hidden_scales) = build(&mut hidden_comps, now + 10_000_000);
    assert!(hidden_scales.is_empty(), "hidden hero tile emits no press scale");
    assert!(!hidden_scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 501, .. })));
    assert!(hidden_scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == "!")));
    let mut tree = ctk::TreeBuilder::new(
        crate::components::header::ids::ROOT_NODE_ID,
        crate::components::header::ids::ROOT_NODE_ID,
    );
    tree.push_child(
        crate::components::header::ids::ROOT_NODE_ID,
        crate::components::header::ids::DRAWING_WORKSPACE_ROOT_NODE_ID,
        accesskit::Node::new(accesskit::Role::GenericContainer),
    );
    let update = hidden_comps.build_accessibility(&(), tree, accesskit::Node::new(accesskit::Role::Window));
    assert!(update.nodes.iter().any(|(_, n)| n.author_id() == Some("gallery-item-0-import-note")));
}

#[test]
fn phone_root_capy_title_is_one_capy_button_while_desktop_title_stays_window_drag() {
    let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        for rtl in [false, true] {
            for (name, bar) in [
                ("portrait", Bar { rtl, ..Bar::phone(390.0, ROOT) }),
                ("landscape", Bar { rtl, viewport: [844.0, 390.0], ..Bar::phone(844.0, ROOT) }),
            ] {
                let (mounted, assembly, a11y) = bar.mount_scene_a11y(&theme);
                let top = mounted.spec.top_bar;
                assert!(part_rect(&mounted.bar_parts, GalleryPart::Folder).is_none(), "{name} rtl={rtl}");
                let capy = part_rect(&mounted.bar_parts, GalleryPart::Capy).expect("phone Capy");
                let icon_rect = assembly
                    .list
                    .commands
                    .iter()
                    .find_map(|cmd| match cmd {
                        DrawCmd::Icon { rect, icon, .. } if icon.as_str() == "capy-looking-up" && rect.intersect(top) == *rect => Some(*rect),
                        _ => None,
                    })
                    .expect("Capy icon");
                let title_rect = assembly
                    .list
                    .commands
                    .iter()
                    .find_map(|cmd| match cmd {
                        DrawCmd::TextRun(run) if run.text.as_ref() == "Capy Canvas" && run.rect.intersect(top) == run.rect => Some(run.rect),
                        _ => None,
                    })
                    .expect("Capy Canvas title");
                let icon_pt = center(icon_rect);
                let title_pt = center(title_rect);
                assert!(capy.contains(icon_pt) && capy.contains(title_pt), "{name} rtl={rtl}: {capy:?} icon={icon_rect:?} title={title_rect:?}");
                assert_eq!(assembly.hits.hit_test(icon_pt).map(|(_, h, _)| h.part_key), Some(GalleryPart::Capy.key()), "{name} rtl={rtl} icon hit");
                assert_eq!(assembly.hits.hit_test(title_pt).map(|(_, h, _)| h.part_key), Some(GalleryPart::Capy.key()), "{name} rtl={rtl} title hit");

                let capy_nodes: Vec<_> = a11y
                    .nodes
                    .iter()
                    .filter(|(_, node)| node.author_id() == Some("gallery-capy"))
                    .collect();
                assert_eq!(capy_nodes.len(), 1, "{name} rtl={rtl}");
                let node = &capy_nodes[0].1;
                assert_eq!(node.role(), accesskit::Role::Button);
                assert_eq!(node.label(), Some("Capy Canvas"));
                let bounds = node.bounds().expect("capy a11y bounds");
                assert!((bounds.x0 as f32 - capy.x).abs() < 0.01 && (bounds.x1 as f32 - capy.max_x()).abs() < 0.01);
                assert!((bounds.y0 as f32 - capy.y).abs() < 0.01 && (bounds.y1 as f32 - capy.max_y()).abs() < 0.01);

                let (_, hovered) = Bar { hover: Some(GalleryPart::Capy), ..bar.clone_shape() }.mount_scene(&theme);
                let face = hovered
                    .list
                    .commands
                    .iter()
                    .find_map(|cmd| match cmd {
                        DrawCmd::QuadSdf { rect, fill, .. } if fill[3] > 0.0 && rect.intersect(capy) == *rect => Some(*rect),
                        _ => None,
                    })
                    .expect("unified hover fill");
                assert!(face.contains(icon_pt) && face.contains(title_pt), "{name} rtl={rtl}: hover face {face:?} covers icon and title");
            }

            let desktop = Bar { rtl, plain_place: true, path: vec![("Capy Canvas", false)], ..Bar::desktop(1440.0, ROOT) };
            let (mounted, assembly) = desktop.mount_scene(&theme);
            let top = mounted.spec.top_bar;
            let capy = part_rect(&mounted.bar_parts, GalleryPart::Capy).expect("desktop Capy");
            assert_eq!(capy.width, gm::HEADER_SIZE.tile(), "desktop rtl={rtl}: Capy stays on icon tile");
            let title_rect = assembly
                .list
                .commands
                .iter()
                .find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.as_ref() == "Capy Canvas" && run.rect.intersect(top) == run.rect => Some(run.rect),
                    _ => None,
                })
                .expect("desktop title");
            let title_pt = center(title_rect);
            assert!(!capy.contains(title_pt), "desktop rtl={rtl}: Capy does not include title");
            assert!(assembly.hits.caption_at(title_pt, &[], None), "desktop rtl={rtl}: title keeps window-drag behaviour");
        }
    }
}

#[test]
fn gallery_arrangement_and_locate_slot_keep_pinned_slots_and_respect_rtl_and_bounds() {
    let pinned = [0usize, 2, 5];
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 0), None);
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 1), Some(0));
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 2), None);
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 3), Some(1));
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 4), Some(2));
    assert_eq!(GalleryArrangement::movable_slot(&pinned, 5), None);
    assert_eq!(GalleryArrangement::visual_slot(&pinned, 0), 1);
    assert_eq!(GalleryArrangement::visual_slot(&pinned, 1), 3);
    assert_eq!(GalleryArrangement::visual_slot(&pinned, 2), 4);

    let keys = [1u32, 2, 3];
    let arr = ctk::Arrangement::lift(&keys, vec![1], 1).unwrap();
    let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    for rtl in [false, true] {
        let spec = GalleryLayoutSpec::compute_with_progress(
            [1200.0, 800.0],
            EdgeInsets::default(),
            0.0,
            false,
            rtl,
            true,
            false,
            false,
            false,
            6,
            0.0,
            SIDEBAR_WIDTH,
        );
        let c0 = spec.cell_rect_in_viewport(0, 0.0);
        let c1 = spec.cell_rect_in_viewport(1, 0.0);
        let c3 = spec.cell_rect_in_viewport(3, 0.0);
        let c5 = spec.cell_rect_in_viewport(5, 0.0);

        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, [c0.x + 10.0, 10.0], &arr), ctk::GridHit::Outside);
        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, center(c0), &arr), ctk::GridHit::Keep);
        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, center(c5), &arr), ctk::GridHit::Keep);
        let gutter_x = if rtl { c1.max_x() + (c0.x - c1.max_x()) * 0.5 } else { c0.max_x() + (c1.x - c0.max_x()) * 0.5 };
        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, [gutter_x, center(c0)[1]], &arr), ctk::GridHit::Keep);
        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, [center(c0)[0], c5.max_y() + 40.0], &arr), ctk::GridHit::RestBefore(None));
        let trail_x = if rtl { c3.x + 4.0 } else { c3.max_x() - 4.0 };
        assert_eq!(spec.locate_slot::<u32, ()>(0.0, 6, &pinned, [trail_x, center(c3)[1]], &arr), ctk::GridHit::RestBefore(Some(3)));
    }
}

#[test]
fn a_picture_shows_one_status_pill_blue_for_unsaved_and_quiet_for_open() {
    for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
        let tokens = theme.gallery_tokens();
        for (status, shown) in [
            (None, None),
            (Some(GalleryStatus::Open), Some(("Open", tokens.device_pill_text))),
            (Some(GalleryStatus::Unsaved), Some(("Unsaved", tokens.open_pill_text))),
        ] {
            for folder in [false, true] {
                let grid = if folder { Grid::Tiles } else { Grid::Drawings };
                let (mounted, scene) = Bar { status, grid, ..Bar::desktop(1440.0, ROOT) }.mount_scene(&theme);
                let picture = mounted.item_rects[0].2;
                let pills: Vec<_> = scene.list.commands.iter().filter_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if picture.contains([run.rect.x, run.rect.y]) && ["Open", "Unsaved"].contains(&run.text.as_ref()) => Some((run.text.as_ref().to_owned(), run.color)),
                    _ => None,
                }).collect();
                assert_eq!(pills, shown.map(|(label, color)| (label.to_owned(), color.0)).into_iter().collect::<Vec<_>>(), "{status:?} folder={folder}");
            }
        }
    }
}

#[test]
fn the_unsaved_row_sits_directly_above_recently_deleted_and_stays_when_the_list_scrolls() {
    for (folders, scroll) in [(1, 0.0), (40, 0.0), (40, 400.0)] {
        for phone in [false, true] {
            let bar = Bar { sidebar_progress: 1.0, sidebar_folders: folders, sidebar_scroll_y: scroll, phone, ..Bar::desktop(if phone { 390.0 } else { 1280.0 }, ROOT) };
            let mounted = bar.mount(&CapyTheme::dark_default());
            let unsaved = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarEntry(UNSAVED_ROW)).unwrap();
            let trash = part_rect(&mounted.sidebar_parts, GalleryPart::SidebarTrash).unwrap();
            assert_eq!((unsaved.x, unsaved.width, unsaved.height), (trash.x, trash.width, trash.height));
            assert_eq!(unsaved.max_y() + 4.0, trash.y, "{folders} folders, phone={phone}");
        }
    }
}

#[test]
fn the_wide_selection_bar_ends_with_more_and_done_like_the_compact_one() {
    let theme = CapyTheme::dark_default();
    let bar = Bar { select_mode: true, ..Bar::desktop(1440.0, ROOT) };
    let mut actions = bar.mount(&theme).bar_parts;
    actions.retain(|(part, _)| !matches!(part, GalleryPart::WindowControl(_) | GalleryPart::Crumb(_) | GalleryPart::Capy));
    actions.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    let order: Vec<_> = actions.iter().map(|(part, _)| *part).collect();
    assert_eq!(order[order.len() - 3..], [GalleryPart::SelectAll, GalleryPart::BulkMore, GalleryPart::SelectToggle], "{order:?}");
    let narrowest_wide = (600..1440).find(|&width| {
        let parts = Bar { viewport: [width as f32, 900.0], ..bar.clone_shape() }.mount(&theme).bar_parts;
        assert_disjoint(&parts);
        part_rect(&parts, GalleryPart::BulkDuplicate).is_some()
    });
    assert!(narrowest_wide.is_some_and(|width| width > 600), "a narrow bar takes its compact form: {narrowest_wide:?}");
}

#[test]
fn unsaved_keeps_select_and_puts_save_all_in_more_only_where_the_title_would_not_fit() {
    use layer_ui::MessageId as Id;
    let theme = CapyTheme::light_default();
    let mut arrangements = std::collections::BTreeSet::new();
    for &language in layer_ui::localization::SHIPPED_LANGUAGES {
        let loc = layer_ui::Localizer::shared(language);
        let mut args = layer_ui::FluentArgs::new();
        args.set("count", 12);
        let title: &'static str = Box::leak(loc.format(Id::GALLERY_UNSAVED_COUNT, &args).into_boxed_str());
        let path = [(title, false)];
        for (bar, wide) in [(Bar::desktop(1440.0, &path), true), (Bar::desktop(744.0, &path), true), (Bar::phone(390.0, &path), false), (Bar::phone(320.0, &path), false)] {
            for rtl in [false, true] {
                let bar = Bar { save_all: Some(true), language: Some(language), rtl, capabilities: NO_WINDOW_CONTROLS, ..bar.clone_shape() };
                let case = format!("{language:?} at {} rtl={rtl}", bar.viewport[0]);
                let parts = bar.mount(&theme).bar_parts;
                assert_disjoint(&parts);
                let shows = |part| part_rect(&parts, part).is_some();
                assert!(shows(GalleryPart::SelectToggle), "{case}: Select stays");
                assert!(shows(GalleryPart::SaveAll) != shows(GalleryPart::More), "{case}: Save All is on the bar or in More: {parts:?}");
                assert!(!wide || shows(GalleryPart::SaveAll), "{case}: {parts:?}");
                if !wide {
                    let whole = part_rect(&Bar { viewport: [600.0, 780.0], ..bar.clone_shape() }.mount(&theme).bar_parts, GalleryPart::Folder).unwrap().width;
                    let title = part_rect(&parts, GalleryPart::Folder).unwrap().width;
                    assert!(title == whole || shows(GalleryPart::More), "{case}: Save All makes room for the title first: {title} of {whole}");
                    arrangements.insert(shows(GalleryPart::SaveAll));
                }
                assert!(![GalleryPart::NewDrawing, GalleryPart::Import, GalleryPart::Files].into_iter().any(shows), "{case}: {parts:?}");

                let selecting = Bar { select_mode: true, ..bar.clone_shape() }.mount(&theme);
                let actions: Vec<_> = selecting.bar_parts.iter().chain(&selecting.bottom_bar_parts)
                    .filter(|(part, _)| !matches!(part, GalleryPart::Crumb(_) | GalleryPart::Capy | GalleryPart::Back)).map(|(part, _)| *part).collect();
                assert!(actions.contains(&GalleryPart::SelectToggle) && !actions.iter().any(|part| matches!(part, GalleryPart::SaveAll | GalleryPart::BulkDuplicate | GalleryPart::BulkDelete | GalleryPart::BulkShare)), "{case}: {actions:?}");
            }
        }
    }
    assert_eq!(arrangements.len(), 2, "phones need both arrangements");
}

#[test]
fn save_all_takes_the_place_of_new_and_dims_when_nothing_is_unsaved() {
    let theme = CapyTheme::dark_default();
    let new = part_rect(&Bar::desktop(1440.0, ROOT).mount(&theme).bar_parts, GalleryPart::NewDrawing).unwrap();
    for enabled in [true, false] {
        let (mounted, _, tree) = Bar { save_all: Some(enabled), ..Bar::desktop(1440.0, ROOT) }.mount_scene_a11y(&theme);
        let save_all = part_rect(&mounted.bar_parts, GalleryPart::SaveAll).unwrap();
        assert_eq!((save_all.max_x(), save_all.y, save_all.height), (new.max_x(), new.y, new.height));
        let node = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("gallery-save-all")).map(|(_, node)| node).unwrap();
        assert_eq!((node.label(), node.is_disabled()), (Some("Save All"), !enabled));
    }
}
