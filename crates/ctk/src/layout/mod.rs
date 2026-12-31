mod flex;
mod overflow;
mod scroll;

pub use ctk_scene::Size;
pub use flex::{
    Flex, Grid, Main, Span, fit_strip, grid_nav, place, resize_rect_by_edges, strip_natural_width,
    wrap,
};
pub use overflow::{OverflowCell, OverflowRows};
pub use scroll::{ListRow, ListRowScope, ListRows, MAX_POOLED_VISIBLE_ROWS, ScrollExtent, VirtualList, visible_rows};

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::Rect;

    fn arrays(rects: impl IntoIterator<Item = Rect>) -> Vec<[f32; 4]> { rects.into_iter().map(Rect::to_array).collect() }

    #[test]
    fn spans_grid_and_virtual_list_place_nested_rows_and_chips() {
        let body = Rect::new(86.4, 48.0 + 36.0, 241.6, 220.79999 - 36.0);
        let list_vp = place(body, Span::inset(8.0, 16.0), Span::inset(8.0, 16.0));
        let grid = Grid::new(2, 26.0).gap(2.0, 2.0);
        let groups_h = grid.height(2) + 10.0;
        let mut rects = Vec::new();
        for idx in 0..2 {
            let chip = grid.cell(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            rects.extend([
                chip,
                place(chip, Span::start(6.0, 14.0), Span::Center { size: 14.0 }),
                place(chip, Span::Fill { before: 24.0, after: 4.0, min: 8.0 }, Span::Center { size: 15.0 }),
            ]);
        }
        let list = VirtualList::new(3, 70.0, 68.0);
        assert_eq!(list.rows(groups_h, list_vp.height), 0..3);
        for idx in list.rows(groups_h, list_vp.height) {
            let row = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y + groups_h);
            rects.extend([
                row,
                place(row, Span::start(8.0, 18.0), Span::Center { size: 18.0 }),
                place(row, Span::Fill { before: 32.0, after: 8.0, min: 16.0 }, Span::start(6.0, 16.0)),
            ]);
        }
        assert_eq!(arrays(rects), [
            [94.4, 92.0, 111.8, 26.0], [100.4, 98.0, 14.0, 14.0], [118.4, 97.5, 83.8, 15.0],
            [208.20001, 92.0, 111.8, 26.0], [214.20001, 98.0, 14.0, 14.0], [232.20001, 97.5, 83.8, 15.0],
            [94.4, 128.0, 225.6, 68.0], [102.4, 153.0, 18.0, 18.0], [126.4, 134.0, 185.6, 16.0],
            [94.4, 198.0, 225.6, 68.0], [102.4, 223.0, 18.0, 18.0], [126.4, 204.0, 185.6, 16.0],
            [94.4, 268.0, 225.6, 68.0], [102.4, 293.0, 18.0, 18.0], [126.4, 274.0, 185.6, 16.0],
        ]);
        let scrolled = ScrollExtent::new(Size::new(225.6, 168.79999), Size::new(225.6, groups_h + list.height()), [0.0, 130.0]);
        assert_eq!((scrolled.offset, scrolled.content), ([0.0, 77.20001], Size::new(225.6, 246.0)));
    }

    #[test]
    fn flex_row_packs_leading_and_trailing_fixed_slots_around_fill() {
        let center = |size| Span::Center { size };
        let row = Flex::row()
            .slot_after(4.0, Main::Fixed(24.0), center(24.0))
            .slot_after(2.0, Main::Fixed(24.0), center(24.0))
            .slot_after(2.0, Main::Fixed(32.0), center(32.0))
            .slot_after(6.0, Main::Fill { min: 16.0 }, center(16.0))
            .slot_after(4.0, Main::Fixed(12.0), center(12.0))
            .slot_after(4.0, Main::Fixed(16.0), center(16.0));
        let row_r = Rect::new(995.4, 583.4, 231.59998, 44.0);
        let placed = row.place(place(row_r, Span::Fill { before: 0.0, after: 4.0, min: 0.0 }, Span::FILL));
        assert_eq!(arrays(placed.into_iter().map(|(_, r)| r)), [
            [999.4, 593.4, 24.0, 24.0], [1025.4, 593.4, 24.0, 24.0], [1051.4, 589.4, 32.0, 32.0],
            [1089.4, 597.4, 97.599976, 16.0], [1191.0, 599.4, 12.0, 12.0], [1207.0, 597.4, 16.0, 16.0],
        ]);
    }

    #[test]
    fn flex_overflow_hides_what_does_not_fit_and_window_culls_columns() {
        let toggles = (0..4).fold(Flex::row().gap(2.0).overflow(0.5), |f, _| f.slot(Main::Fixed(25.0), Span::FILL));
        let placed = toggles.place(Rect::new(995.4, 554.4, 80.0, 25.0));
        assert_eq!(placed.map(|(_, r)| r.x).collect::<Vec<_>>(), [995.4, 1022.4, 1049.4]);
        let sliders = (0..8).fold(Flex::column().gap(4.0).window(-80.0, 168.79999 + 80.0), |f, _| f.slot(Main::Fixed(36.0), Span::FILL));
        let placed: Vec<_> = sliders.place(Rect::new(94.4, 319.2, 225.6, 168.79999)).collect();
        assert_eq!(placed.len(), 7);
        assert_eq!(arrays(placed[..5].iter().map(|(_, r)| *r)), [
            [94.4, 319.2, 225.6, 36.0], [94.4, 359.2, 225.6, 36.0], [94.4, 399.2, 225.6, 36.0],
            [94.4, 439.2, 225.6, 36.0], [94.4, 479.2, 225.6, 36.0],
        ]);
    }

    #[test]
    fn homogeneous_grid_gives_spare_pixels_to_the_first_columns() {
        let grid = Grid::new(6, 26.).gap(4., 2.);
        let cells = (0..6).map(|i| grid.homogeneous_cell(226., i));
        assert_eq!(arrays(cells), [[0., 0., 35., 26.], [39., 0., 35., 26.], [78., 0., 34., 26.],
            [116., 0., 34., 26.], [154., 0., 34., 26.], [192., 0., 34., 26.]]);
        assert_eq!(grid.homogeneous_cell(226., 6), Rect::new(0., 28., 35., 26.));
        assert_eq!(Grid::new(2, 26.).gap(3., 0.).homogeneous_cell(226., 1), Rect::new(115., 0., 111., 26.));
        assert_eq!(Grid::new(2, 26.).homogeneous_cell(51.5, 1), Rect::new(26., 0., 25.5, 26.));
        assert_eq!(grid.min_cell(16.).homogeneous_cell(10., 1), Rect::new(20., 0., 16., 26.));
    }

    #[test]
    fn grid_splits_two_columns_and_clamps_visible_rows() {
        let grid = Grid::new(2, 16.0);
        let cells = (0..2).map(|i| grid.cell(225.6, i).translate(94.4, 92.0));
        assert_eq!(arrays(cells), [[94.4, 92.0, 112.8, 16.0], [207.20001, 92.0, 112.8, 16.0]]);
        assert_eq!(visible_rows(1000, 130.0, 168.8, 48.0), 0..11);
        assert_eq!(visible_rows(1000, 4800.0, 900.0, 22.0).len(), MAX_POOLED_VISIBLE_ROWS);
    }

    #[test]
    fn responsive_grid_virtualizes_mirrors_rtl_and_navigates_2d() {
        let grid = Grid::responsive_clamped(640.0, 150.0, 2, 6, 16.0, 120.0).gap(16.0, 16.0);
        assert_eq!(grid.cols(), 3);
        let c0 = grid.cell(640.0, 0);
        let c2 = grid.cell(640.0, 2);
        assert!(c0.x < c2.x);
        assert_eq!(grid.slot_at(640.0, [c2.x + 5.0, c2.y + 5.0], 10), Some(2));
        assert_eq!(grid.slot_at(640.0, [c0.max_x() + 4.0, c0.y + 5.0], 10), None);

        let rtl = grid.rtl(true);
        let r0 = rtl.cell(640.0, 0);
        let r2 = rtl.cell(640.0, 2);
        assert!(r0.x > r2.x);
        assert_eq!(rtl.slot_at(640.0, [r0.x + 5.0, r0.y + 5.0], 10), Some(0));

        assert_eq!(grid.visible_cells(300, 0.0, 260.0), 0..27);
        let top_prefetch = grid.prefetch_cells(300, 0.0, 260.0, 1.0);
        assert!(top_prefetch.start == 0 && top_prefetch.end >= 27);
        let prefetch = grid.prefetch_cells(300, 1000.0, 260.0, 1.0);
        assert!(prefetch.start < 18 && prefetch.end > 30);

        let key = |keysym| crate::text_edit::KeyPress {
            keysym,
            utf8: String::new(),
            modifiers: crate::text_edit::KeyModifiers::default(),
        };
        assert_eq!(grid_nav(0, 10, 3, false, &key(crate::text_edit::KEYSYM_RIGHT)), Some(1));
        assert_eq!(grid_nav(0, 10, 3, true, &key(crate::text_edit::KEYSYM_LEFT)), Some(1));
        assert_eq!(grid_nav(1, 10, 3, false, &key(crate::text_edit::KEYSYM_DOWN)), Some(4));
        assert_eq!(grid_nav(4, 10, 3, false, &key(crate::text_edit::KEYSYM_UP)), Some(1));
        assert_eq!(grid_nav(4, 10, 3, false, &key(crate::text_edit::KEYSYM_END)), Some(9));
        assert_eq!(grid_nav(4, 10, 3, false, &key(crate::text_edit::KEYSYM_HOME)), Some(0));
    }
}
