use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteGridLayout {
    pub columns: i32,
    pub pitch: i32,
    pub gap: i32,
    width: i32,
}
impl PaletteGridLayout {
    pub const GAP: i32 = 4;
    pub const TILE: i32 = 34;
    pub const VIEWPORT_MIN_ROWS: usize = 2;
    pub const VIEWPORT_MAX_ROWS: usize = 4;
    pub fn new(width: i32) -> Self {
        Self::new_scaled(width, Self::TILE, Self::GAP)
    }
    pub fn new_scaled(width: i32, tile: i32, gap: i32) -> Self {
        Self::with_min_columns(width, tile, gap, |_| if tile > Self::TILE { 4 } else { 6 })
    }
    pub fn paired(width: i32, tile: i32, gap: i32) -> Self {
        let min_pitch = ((tile.max(1) as f32 * 0.8).floor() as i32 + gap.max(1)).max(gap.max(1) + 1);
        Self::with_min_columns(width, tile, gap, |width| (if tile > Self::TILE { 4 } else { 6 }).min(((width + gap.max(1)) / min_pitch).max(1)))
    }
    fn with_min_columns(width: i32, tile: i32, gap: i32, min_columns: impl FnOnce(i32) -> i32) -> Self {
        let width = width.max(1);
        let gap = gap.max(1);
        let tile = tile.max(1);
        let min_columns = min_columns(width);
        let columns = (((width + gap) as f32 / (tile + gap) as f32).round() as i32)
            .max(min_columns)
            .min(((width + gap) / (gap + 1)).max(1));
        Self { columns, pitch: ((width + gap) / columns).max(gap + 1), gap, width }
    }
    pub fn rows_for_cells(self, cells: usize) -> usize {
        cells.div_ceil(self.columns as usize).max(1)
    }
    pub fn height_for_rows(self, rows: usize) -> i32 {
        rows.max(1) as i32 * self.pitch - self.gap
    }
    pub fn preferred_viewport_height(self, cells: usize) -> i32 {
        self.height_for_rows(self.rows_for_cells(cells).clamp(Self::VIEWPORT_MIN_ROWS, Self::VIEWPORT_MAX_ROWS))
    }
    pub fn slot_at(self, point: [f32; 2], cells: usize) -> Option<usize> {
        if point[0] < 0. || point[0] >= self.width as f32 || point[1] < 0. || !point.into_iter().all(f32::is_finite) {
            return None;
        }
        let column = (point[0] * self.columns as f32 / (self.width + self.gap) as f32) as usize;
        let row = (point[1] / self.pitch as f32) as usize;
        let index = row.checked_mul(self.columns as usize)?.checked_add(column)?;
        (index < cells).then_some(index)
    }
    pub fn cell(self, index: usize) -> crate::Bounds {
        let cell = (self.width + self.gap) as f32 / self.columns as f32;
        let index = index as i32;
        let x = ((index % self.columns) as f32 * cell).round();
        let next = (((index % self.columns) + 1) as f32 * cell).round();
        crate::Bounds { x, y: (index / self.columns * self.pitch) as f32,
            width: next - x - self.gap as f32, height: (self.pitch - self.gap) as f32 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum PaletteCommand {
    NewPalette,
    ImportPalette,
    RenamePalette { id: u64 },
    ExportPalette { id: u64, format: PaletteFormat },
    RemovePalette { id: u64 },
    RenameColor { id: u64 },
    Library { action: ColorLibraryAction },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaletteMenuTarget {
    Library,
    Palette { id: u64 },
    Color { id: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PaletteMenuItem {
    pub label: std::sync::Arc<str>,
    pub enabled: bool,
    pub command: Option<PaletteCommand>,
    pub sections: Vec<Vec<PaletteMenuItem>>,
}
impl PaletteMenuItem {
    fn new(label: std::sync::Arc<str>, command: PaletteCommand, enabled: bool) -> Self {
        Self {
            label,
            enabled,
            command: Some(command),
            sections: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PaletteTileView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub name: String,
    pub color: RgbColor,
    pub rgba: [f32; 4],
    pub detail: String,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PaletteChoiceView {
    pub id: u64,
    pub name: String,
    pub preview: Vec<[f32; 4]>,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PalettePanelView {
    pub edit_dialog: crate::DialogIntent,
    pub delete_dialog: crate::DialogIntent,
    pub palette: u64,
    pub name: String,
    pub swatches: Vec<PaletteTileView>,
    pub history: Vec<PaletteTileView>,
    pub palettes: Vec<PaletteChoiceView>,
    pub color_name: String,
    pub color_detail: String,
    pub can_name: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SwatchSectionView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub palette: Option<u64>,
    pub title: String,
    pub count: String,
    pub tiles: Vec<PaletteTileView>,
    pub can_add: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SwatchSheetView {
    pub sections: Vec<SwatchSectionView>,
    pub empty: Option<String>,
}

impl SwatchSheetView {
    pub fn new(
        library: &ColorLibrary,
        query: &str,
        current: RgbColor,
        preview: impl Fn(RgbColor) -> [f32; 4],
        localizer: &crate::Localizer,
    ) -> Self {
        let typed = query.trim();
        let query = crate::search::normalize(typed);
        let hex = query.trim_start_matches('#');
        let found = |name: &str, color: RgbColor| {
            crate::search::normalize(name).contains(&query) || (!hex.is_empty() && ColorLibrary::hex_preview(color)[1..].to_lowercase().contains(hex))
        };
        let section = |palette: Option<u64>, title: &str, entries: Vec<(Option<u64>, &str, RgbColor)>| {
            let whole = query.is_empty() || crate::search::normalize(title).contains(&query);
            let total = entries.len();
            let tiles: Vec<_> = entries
                .into_iter()
                .filter(|(_, name, color)| whole || found(name, *color))
                .map(|(id, name, color)| PaletteTileView {
                    id,
                    detail: ColorLibrary::tile_detail(name, color),
                    name: name.into(),
                    color,
                    rgba: preview(color),
                    current: color == current,
                })
                .collect();
            if tiles.is_empty() && !(whole && palette.is_some()) {
                return None;
            }
            let count = if whole {
                total.to_string()
            } else {
                let mut args = crate::FluentArgs::new();
                args.set("shown", tiles.len());
                args.set("total", total);
                localizer.format(crate::MessageId::NATIVE_COLOR_SWATCH_MATCHES, &args)
            };
            Some(SwatchSectionView { palette, title: title.into(), count, tiles, can_add: whole && palette.is_some() })
        };
        let saved_name = |color: RgbColor| {
            library.palettes.iter().flat_map(|p| &p.swatches).find(|s| s.color == color).map_or("", |s| s.name.as_str())
        };
        let recent = localizer.text(crate::MessageId::NATIVE_PALETTES_RECENT);
        let sections: Vec<_> = std::iter::once(section(None, &recent, library.history.iter().map(|c| (None, saved_name(*c), *c)).collect()))
            .chain(library.palettes.iter().map(|p| section(Some(p.id), &p.name, p.swatches.iter().map(|s| (Some(s.id), s.name.as_str(), s.color)).collect())))
            .flatten()
            .collect();
        let empty = sections.is_empty().then(|| {
            let mut args = crate::FluentArgs::new();
            args.set("query", typed);
            localizer.format(crate::MessageId::NATIVE_COLOR_SWATCH_NO_MATCH, &args)
        });
        Self { sections, empty }
    }
}

fn selected_swatch_ref(palette: &ColorPalette, current: RgbColor, previous: Option<u64>) -> Option<&SavedColor> {
    palette.swatches.iter().find(|s| Some(s.id) == previous && s.color == current)
        .or_else(|| palette.swatches.iter().find(|s| s.color == current))
}

pub fn selected_swatch(palette: &ColorPalette, current: RgbColor, previous: Option<u64>) -> Option<u64> {
    selected_swatch_ref(palette, current, previous).map(|s| s.id)
}

impl ColorLibrary {
    pub fn check(&self, action: ColorLibraryAction, localizer: &crate::Localizer) -> Result<(), String> {
        self.clone().apply(self.prepare_creation(action, localizer)?).map(|_| ())
    }
    pub fn color_name(&self, current: RgbColor, localizer: &crate::Localizer) -> String {
        self.current_name(current)
            .map_or_else(|| localizer.text(Self::suggested_name(current)).to_string(), str::to_owned)
    }
    pub fn active_swatch(&self, palette: u64, id: u64) -> Option<&SavedColor> {
        (self.active == palette).then(|| self.active_palette().swatches.iter().find(|s| s.id == id)).flatten()
    }
    pub fn selected_color(&self, current: RgbColor) -> Option<&SavedColor> {
        selected_swatch_ref(self.active_palette(), current, self.selected)
    }
    pub fn selected_color_info(&self, current: RgbColor, localizer: &crate::Localizer) -> (Option<u64>, String) {
        let saved = self.selected_color(current);
        (saved.map(|s| s.id), saved.map_or_else(|| self.color_name(current, localizer), |s| s.name.clone()))
    }
    pub fn selected_color_name(&self, current: RgbColor, localizer: &crate::Localizer) -> String {
        self.selected_color_info(current, localizer).1
    }
    pub fn color_detail(colors: &ColorState) -> String {
        let mut detail = Self::hex_preview(colors.picker_base());
        if colors.hdr_intensity() != 0. {
            detail.push_str(&format!(" · {:+.1} EV", colors.hdr_intensity()));
        }
        detail
    }
    pub fn tile_detail(name: &str, color: RgbColor) -> String {
        format!(
            "{name} · {} · {}",
            Self::hex_preview(color),
            color.space.name()
        )
    }
    pub fn matching_palettes(&self, query: &str) -> impl Iterator<Item = &ColorPalette> {
        let query = crate::search::normalize(query.trim());
        self.palettes.iter().filter(move |palette| query.is_empty() || crate::search::normalize(&palette.name).contains(&query))
    }
    pub fn preview_colors(palette: &ColorPalette) -> impl ExactSizeIterator<Item = RgbColor> + '_ {
        let count = palette.swatches.len().min(5);
        (0..count).map(move |i| {
            let index = if count == 1 {
                0
            } else {
                i * (palette.swatches.len() - 1) / (count - 1)
            };
            palette.swatches[index].color
        })
    }
    pub fn context_menu(&self, target: PaletteMenuTarget, request: u64, localizer: &crate::Localizer) -> Result<crate::ContextMenu, String> {
        fn entry(item: PaletteMenuItem, request: u64) -> crate::ContextMenuItem {
            let mut result = match item.command {
                Some(PaletteCommand::Library { action }) => crate::ContextMenuItem::command(item.label.as_ref(), crate::UiAction::Color { action: ColorAction::Library { action } }),
                Some(command) => crate::ContextMenuItem::command(item.label.as_ref(), crate::UiAction::PaletteCommand { request, command }),
                None => crate::ContextMenuItem::submenu(&item.label, item.sections.into_iter().map(|section| section.into_iter().map(|item| entry(item, request)).collect()).collect()),
            };
            result.enabled = item.enabled;
            result
        }
        let title = match target {
            PaletteMenuTarget::Library => localizer.text(crate::MessageId::WORKSPACE_PANEL_PALETTES).to_string(),
            PaletteMenuTarget::Palette { id } => self.palettes.iter().find(|p| p.id == id).ok_or("Palette no longer exists")?.name.clone(),
            PaletteMenuTarget::Color { id } => self.swatch(id).ok_or("Swatch no longer exists")?.name.clone(),
        };
        let sections = self.menu(target, localizer)?.into_iter().map(|section| section.into_iter().map(|item| entry(item, request)).collect()).collect();
        Ok(crate::ContextMenu { title, sections })
    }

    pub(crate) fn command_enabled(&self, command: &PaletteCommand, localizer: &crate::Localizer) -> bool {
        let target = match command {
            PaletteCommand::NewPalette | PaletteCommand::ImportPalette => PaletteMenuTarget::Library,
            PaletteCommand::RenamePalette { id } | PaletteCommand::RemovePalette { id } | PaletteCommand::ExportPalette { id, .. } => PaletteMenuTarget::Palette { id: *id },
            PaletteCommand::RenameColor { id } => PaletteMenuTarget::Color { id: *id },
            PaletteCommand::Library { .. } => return true,
        };
        fn contains(sections: &[Vec<PaletteMenuItem>], command: &PaletteCommand) -> bool {
            sections.iter().flatten().any(|i| i.enabled && (i.command.as_ref() == Some(command) || contains(&i.sections, command)))
        }
        self.menu(target, localizer).is_ok_and(|sections| contains(&sections, command))
    }
    pub fn menu(&self, target: PaletteMenuTarget, localizer: &crate::Localizer) -> Result<Vec<Vec<PaletteMenuItem>>, String> {
        use PaletteCommand as C;
        let text = |message| localizer.text(message);
        Ok(match target {
            PaletteMenuTarget::Library => vec![vec![
                PaletteMenuItem::new(
                    text(crate::MessageId::NATIVE_PALETTES_MENU_NEW),
                    C::NewPalette,
                    self.palettes.len() < Self::MAX_PALETTES,
                ),
                PaletteMenuItem::new(
                    text(crate::MessageId::NATIVE_PALETTES_MENU_IMPORT),
                    C::ImportPalette,
                    self.palettes.len() < Self::MAX_PALETTES,
                ),
            ]],
            PaletteMenuTarget::Palette { id } => {
                if !self.palettes.iter().any(|p| p.id == id) {
                    return Err("Palette no longer exists".into());
                }
                let formats = PaletteFormat::ALL.map(|format| {
                    PaletteMenuItem::new(format.label().into(), C::ExportPalette { id, format }, true)
                });
                vec![
                    vec![
                        PaletteMenuItem::new(text(crate::MessageId::NATIVE_PALETTES_MENU_RENAME), C::RenamePalette { id }, true),
                        PaletteMenuItem {
                            label: text(crate::MessageId::NATIVE_PALETTES_MENU_EXPORT),
                            enabled: true,
                            command: None,
                            sections: vec![formats[..1].to_vec(), formats[1..].to_vec()],
                        },
                    ],
                    vec![PaletteMenuItem::new(
                        text(crate::MessageId::NATIVE_PALETTES_MENU_REMOVE),
                        C::RemovePalette { id },
                        self.palettes.len() > 1,
                    )],
                ]
            }
            PaletteMenuTarget::Color { id } => {
                let palette = self
                    .palettes
                    .iter()
                    .find(|p| p.swatches.iter().any(|s| s.id == id))
                    .ok_or("Swatch no longer exists")?
                    .id;
                let library = |action| C::Library { action };
                vec![
                    vec![
                        PaletteMenuItem::new(text(crate::MessageId::NATIVE_PALETTES_MENU_RENAME_COLOR), C::RenameColor { id }, true),
                        PaletteMenuItem::new(
                            text(crate::MessageId::NATIVE_PALETTES_MENU_REMOVE_COLOR),
                            library(ColorLibraryAction::Remove { id }),
                            true,
                        ),
                    ],
                    vec![
                        PaletteMenuItem::new(
                            text(crate::MessageId::COMMANDS_UNDO_COLOR_REORDER),
                            library(ColorLibraryAction::UndoReorder { palette }),
                            self.can_undo_reorder(palette, false),
                        ),
                        PaletteMenuItem::new(
                            text(crate::MessageId::COMMANDS_REDO_COLOR_REORDER),
                            library(ColorLibraryAction::RedoReorder { palette }),
                            self.can_undo_reorder(palette, true),
                        ),
                    ],
                ]
            }
        })
    }
}

impl PalettePanelView {
    pub const EDIT_DIALOG: crate::DialogIntent = crate::DialogIntent::alert_editor(Some(crate::DialogPrimary::Action), false);
    pub const DELETE_DIALOG: crate::DialogIntent = crate::DialogIntent::alert();
    pub fn new(
        colors: &ColorState,
        library: &ColorLibrary,
        query: &str,
        preview: impl Fn(RgbColor) -> [f32; 4],
        localizer: &crate::Localizer,
    ) -> Self {
        let current = colors.definition();
        let palette = library.active_palette();
        let (selected, color_name) = library.selected_color_info(current, localizer);
        let recently_used = localizer.text(crate::MessageId::NATIVE_PALETTES_RECENTLY_USED);
        let tile = |id, name: &str, color: RgbColor| PaletteTileView {
            id,
            detail: ColorLibrary::tile_detail(name, color),
            name: name.into(),
            color,
            rgba: preview(color),
            current: id.is_some() && id == selected,
        };
        Self {
            edit_dialog:Self::EDIT_DIALOG,
            delete_dialog:Self::DELETE_DIALOG,
            palette: palette.id,
            name: palette.name.clone(),
            swatches: palette
                .swatches
                .iter()
                .map(|s| tile(Some(s.id), &s.name, s.color))
                .collect(),
            history: library
                .history
                .iter()
                .map(|c| tile(None, &recently_used, *c))
                .collect(),
            palettes: library
                .matching_palettes(query)
                .map(|p| PaletteChoiceView {
                    id: p.id,
                    name: p.name.clone(),
                    preview: ColorLibrary::preview_colors(p).map(&preview).collect(),
                    active: p.id == palette.id,
                })
                .collect(),
            color_name,
            color_detail: ColorLibrary::color_detail(colors),
            can_name: !colors.transparent(),
            can_undo: library.can_undo_reorder(palette.id, false),
            can_redo: library.can_undo_reorder(palette.id, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uneven_width_palette_slot_matches_each_cell_center_and_rejects_outside() {
        for width in [95, 186, 226, 253, 400] {
            let grid = PaletteGridLayout::new(width);
            let cells = grid.columns as usize * 3 - 2;
            for index in 0..cells {
                let cell = grid.cell(index);
                assert_eq!(grid.slot_at([cell.x + cell.width / 2., cell.y + cell.height / 2.], cells), Some(index));
            }
            assert_eq!(grid.slot_at([-1., 0.], cells), None);
            assert_eq!(grid.slot_at([width as f32, 0.], cells), None);
            assert_eq!(grid.slot_at([0., 9999.], cells), None);
            assert_eq!(grid.slot_at([f32::NAN, 0.], cells), None);
        }
    }

    #[test]
    fn palette_viewport_uses_actual_cells_with_two_to_four_rows() {
        let grid = PaletteGridLayout::new(226);
        assert_eq!((grid.columns, grid.pitch), (6, 38));
        assert_eq!(grid.rows_for_cells(17 + 1), 3);
        assert_eq!(grid.preferred_viewport_height(17 + 1), 110);
        assert_eq!(grid.preferred_viewport_height(1), 72);
        assert_eq!(grid.preferred_viewport_height(4096 + 1), 148);
    }

    #[test]
    fn palette_grid_cells_fit_constrained_columns_without_horizontal_overflow() {
        for width in 1..=900 {
            let grid = PaletteGridLayout::new(width);
            for index in 0..grid.columns as usize * 5 {
                let cell = grid.cell(index);
                assert!(cell.width > 0. && cell.height > 0., "{width}: {cell:?}");
                assert!(cell.x >= 0. && cell.x + cell.width <= width as f32, "{width}: {cell:?}");
                if index % grid.columns as usize > 0 {
                    let previous = grid.cell(index - 1);
                    assert_eq!(cell.x - previous.x - previous.width, PaletteGridLayout::GAP as f32);
                }
            }
        }
        for (width, columns, pitch) in [(186, 6, 31), (225, 6, 38), (226, 6, 38), (261, 7, 37), (264, 7, 38), (348, 9, 39), (396, 11, 36)] {
            let grid = PaletteGridLayout::new(width);
            assert_eq!((grid.columns, grid.pitch), (columns, pitch));
            for index in 0..grid.columns as usize {
                let cell = grid.cell(index);
                assert!((cell.width - cell.height).abs() <= 1., "{width}: {cell:?}");
            }
        }
    }

    #[test]
    fn scaled_palette_grid_keeps_seven_square_columns_across_opener_sizes() {
        for (width, tile, gap, expected_pitch) in [
            (268, 34, 4, 38),
            (348, 45, 5, 50),
            (388, 51, 6, 56),
            (428, 57, 7, 62),
            (508, 68, 8, 73),
        ] {
            let grid = PaletteGridLayout::new_scaled(width, tile, gap);
            assert_eq!((grid.columns, grid.pitch, grid.gap), (7, expected_pitch, gap), "{width}");
            let cells = 21;
            for index in 0..cells {
                let cell = grid.cell(index);
                assert!(cell.x >= 0. && cell.x + cell.width <= width as f32, "{width}: {cell:?}");
                assert!((cell.width - cell.height).abs() <= 1., "{width}: {cell:?}");
                if index % grid.columns as usize > 0 {
                    let prev = grid.cell(index - 1);
                    assert_eq!(cell.x - prev.x - prev.width, gap as f32);
                }
                assert_eq!(grid.slot_at([cell.x + cell.width * 0.5, cell.y + cell.height * 0.5], cells), Some(index));
            }
        }
    }
    #[test]
    fn swatch_search_matches_width_and_canonical_names_without_rewriting_them() {
        let english = crate::Localizer::shared(crate::UiLanguage::English);
        for (name, query) in [("한글", "한글"), ("Ｆｏｏ", "foo"), ("Foo", "Ｆｏｏ")] {
            let mut library = ColorLibrary::canonical();
            library.apply_canonical(ColorLibraryAction::RenamePalette { id: 1, name: name.into() }).unwrap();
            let sheet = SwatchSheetView::new(&library, query, RgbColor::BLACK, |c| c.rgba, &english);
            assert_eq!(sheet.sections.len(), 1, "{name}: {query}");
            assert_eq!(sheet.sections[0].title, name);
            library.apply_canonical(ColorLibraryAction::RenamePalette { id: 1, name: "Other".into() }).unwrap();
            library.apply_canonical(ColorLibraryAction::Store { palette: 1, name: name.into(), color: RgbColor::BLACK }).unwrap();
            let sheet = SwatchSheetView::new(&library, query, RgbColor::BLACK, |c| c.rgba, &english);
            assert_eq!(sheet.sections[0].tiles[0].name, name);
            assert!(SwatchSheetView::new(&library, "missing", RgbColor::BLACK, |c| c.rgba, &english).sections.is_empty());
        }
    }

    #[test]
    fn swatch_sheet_searches_palette_names_color_names_and_hex() {
        let mut library = ColorLibrary::canonical();
        let sand = RgbColor::new(RgbSpace::Srgb, [0.894, 0.863, 0.769, 1.]).unwrap();
        let blue = RgbColor::new(RgbSpace::Srgb, [0.184, 0.482, 0.612, 1.]).unwrap();
        for (name, color) in [("Sand", sand), ("Blue", blue)] {
            library.apply_canonical(ColorLibraryAction::Store { palette: 1, name: name.into(), color }).unwrap();
        }
        library.history = vec![blue, RgbColor::BLACK];
        let english = crate::Localizer::shared(crate::UiLanguage::English);
        let sheet = |query: &str| SwatchSheetView::new(&library, query, blue, |c| c.rgba, &english);
        let all = sheet("");
        assert_eq!(all.sections.len(), 1 + library.palettes.len());
        assert_eq!(all.sections[0].title, "Recent colors");
        assert_eq!(all.sections[0].tiles[0].name, "Blue");
        assert!(all.sections[0].tiles[0].current && !all.sections[0].can_add && all.sections[1].can_add);
        let named = sheet(" SAND ");
        assert_eq!(named.sections.len(), 1);
        assert_eq!(named.sections[0].count, "1 of 2");
        assert!(!named.sections[0].can_add);
        let hex = sheet("#2F7B");
        assert_eq!(hex.sections.iter().map(|s| s.tiles.len()).sum::<usize>(), 2);
        let palette = sheet(&library.palettes[0].name.to_uppercase());
        assert!(palette.sections.iter().any(|s| s.palette == Some(1) && s.can_add && s.count == "2"));
        let none = sheet("zzz");
        assert!(none.sections.is_empty());
        assert_eq!(none.empty.as_deref(), Some("No palettes or colors match “zzz”."));
    }

    #[test]
    fn menus_and_views_follow_library_state() {
        let english = crate::Localizer::shared(crate::UiLanguage::English);
        let mut library = ColorLibrary::canonical();
        let color = RgbColor::new(RgbSpace::DisplayP3, [1., 0.2, 0.1, 1.]).unwrap();
        for name in ["Red", "Also red"] {
            library
                .apply_canonical(ColorLibraryAction::Store {
                    palette: 1,
                    name: name.into(),
                    color,
                })
                .unwrap();
        }
        let [first, second] = [0, 1].map(|i| library.palettes[0].swatches[i].id);
        let items = library.menu(PaletteMenuTarget::Palette { id: 1 }, &english).unwrap();
        assert!(!items[1][0].enabled, "the last palette cannot be removed");
        let formats: Vec<_> = items[0][1]
            .sections
            .iter()
            .flatten()
            .map(|i| i.command.clone().unwrap())
            .collect();
        assert_eq!(formats.len(), PaletteFormat::ALL.len());
        assert_eq!(
            formats[0],
            PaletteCommand::ExportPalette {
                id: 1,
                format: PaletteFormat::Capycolor
            }
        );
        let colors = library
            .menu(PaletteMenuTarget::Color { id: first }, &english)
            .unwrap();
        assert!(!colors[1][0].enabled && !colors[1][1].enabled);
        library
            .apply_canonical(ColorLibraryAction::Reorder {
                palette: 1,
                id: second,
                before: Some(first),
            })
            .unwrap();
        let colors = library
            .menu(PaletteMenuTarget::Color { id: first }, &english)
            .unwrap();
        assert_eq!(
            colors[1][0].command,
            Some(PaletteCommand::Library {
                action: ColorLibraryAction::UndoReorder { palette: 1 }
            })
        );
        assert!(colors[1][0].enabled);
        assert!(library.menu(PaletteMenuTarget::Color { id: 999 }, &english).is_err());
        let german = crate::Localizer::shared(crate::UiLanguage::German);
        let labels = |localizer: &crate::Localizer| [PaletteMenuTarget::Library, PaletteMenuTarget::Palette { id: 1 }, PaletteMenuTarget::Color { id: first }]
            .into_iter().flat_map(|target| library.menu(target, localizer).unwrap()).flatten().map(|item| item.label).collect::<Vec<_>>();
        let expected = [crate::MessageId::NATIVE_PALETTES_MENU_NEW, crate::MessageId::NATIVE_PALETTES_MENU_IMPORT, crate::MessageId::NATIVE_PALETTES_MENU_RENAME,
            crate::MessageId::NATIVE_PALETTES_MENU_EXPORT, crate::MessageId::NATIVE_PALETTES_MENU_REMOVE, crate::MessageId::NATIVE_PALETTES_MENU_RENAME_COLOR,
            crate::MessageId::NATIVE_PALETTES_MENU_REMOVE_COLOR, crate::MessageId::COMMANDS_UNDO_COLOR_REORDER, crate::MessageId::COMMANDS_REDO_COLOR_REORDER];
        assert_eq!(labels(&german), expected.map(|message| german.text(message)));
        assert_ne!(labels(&german), labels(&english), "menu items follow the selected language");

        let mut state = ColorState::default();
        state.set_color(color).unwrap();
        let view = PalettePanelView::new(&state, &library, "", |c| state.preview(c), &crate::Localizer::shared(crate::UiLanguage::English));
        assert_eq!(view.swatches.iter().filter(|t| t.current).count(), 1);
        let (selected, label) = library.selected_color_info(color, &english);
        let saved = library.active_swatch(library.active, selected.unwrap()).unwrap();
        assert_eq!(label, saved.name);
        assert_eq!(view.color_name, saved.name);
        assert!(view.swatches.iter().any(|tile| tile.id == selected && tile.current));
        assert!(library.active_swatch(u64::MAX, saved.id).is_none());
        assert!(view.can_undo && !view.can_redo);
        assert_eq!(view.palettes[0].preview.len(), 2);
        assert_eq!(
            selected_swatch(library.active_palette(), color, Some(first)),
            Some(first)
        );
        assert_eq!(
            selected_swatch(library.active_palette(), color, None),
            Some(second)
        );
        assert_eq!(
            selected_swatch(library.active_palette(), RgbColor::WHITE, Some(first)),
            None
        );
        assert!(view.swatches[0].detail.ends_with("Display P3"));
        let json = serde_json::to_value(&view).unwrap();
        assert!(json["history"].as_array().unwrap().is_empty());
        assert!(json["swatches"][0]["id"].is_u64());
    }
}
