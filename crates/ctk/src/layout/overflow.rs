#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowCell { Lead, Item(usize), More(usize) }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverflowRows { pub cells: Vec<OverflowCell>, pub columns: usize, pub all_rows: usize }

impl OverflowRows {
    pub fn place(columns: usize, limit: Option<usize>, lead: bool, items: usize, kept: Option<usize>) -> Self {
        let columns = columns.max(1);
        let all = usize::from(lead) + items;
        let room = limit.map_or(all, |rows| rows.max(1).saturating_mul(columns).max(2));
        let more = all > room;
        let lead = lead && (!more || room > 2);
        let shown = if more { room - usize::from(lead) - 1 } else { items };
        let kept = kept.filter(|&kept| kept >= shown && kept < items);
        let item = |place| OverflowCell::Item(kept.filter(|_| place + 1 == shown).unwrap_or(place));
        let cells = lead.then_some(OverflowCell::Lead).into_iter()
            .chain((0..shown).map(item))
            .chain(more.then_some(OverflowCell::More(items - shown)))
            .collect();
        Self { cells, columns, all_rows: all.div_ceil(columns) }
    }

    pub fn rows(&self) -> usize { self.cells.len().div_ceil(self.columns.max(1)) }
    pub fn least_rows(&self) -> usize { self.all_rows.min(2usize.div_ceil(self.columns.max(1))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_count_keeps_the_item_in_use_and_counts_what_it_hides() {
        for columns in 1..5 { for limit in [None, Some(1), Some(2), Some(3)] { for lead in [false, true] { for items in 0..14 {
            for kept in (0..items).map(Some).chain([None]) {
                let flow = OverflowRows::place(columns, limit, lead, items, kept);
                let shown: Vec<usize> = flow.cells.iter().filter_map(|cell| if let OverflowCell::Item(item) = cell { Some(*item) } else { None }).collect();
                let case = format!("{columns} columns, {limit:?}, lead {lead}, {items} items, {kept:?}: {flow:?}");
                assert!(shown.is_sorted_by(|a, b| a < b), "{case}");
                assert!(kept.is_none_or(|kept| shown.contains(&kept)), "{case}");
                let hidden = items - shown.len();
                assert_eq!(flow.cells.last() == Some(&OverflowCell::More(hidden)), hidden > 0, "{case}");
                let leads = flow.cells.first() == Some(&OverflowCell::Lead);
                assert!(leads == lead || lead && hidden > 0 && flow.cells.len() == 2, "the lead goes only where three cells don't fit: {case}");
                let rows = limit.map_or(flow.all_rows, |rows| rows.max(flow.least_rows()));
                assert_eq!(flow.rows(), rows.min(flow.all_rows), "{case}");
            }
        } } } }
    }

    #[test]
    fn the_item_in_use_takes_the_place_before_the_rest() {
        use OverflowCell::{Item, Lead, More};
        assert_eq!(OverflowRows::place(3, Some(2), true, 9, Some(1)).cells, [Lead, Item(0), Item(1), Item(2), Item(3), More(5)]);
        assert_eq!(OverflowRows::place(3, Some(2), true, 9, Some(7)).cells, [Lead, Item(0), Item(1), Item(2), Item(7), More(5)]);
        assert_eq!(OverflowRows::place(2, Some(1), true, 9, Some(7)).cells, [Item(7), More(8)]);
        assert_eq!(OverflowRows::place(1, Some(2), true, 9, Some(7)).cells, [Item(7), More(8)]);
        assert_eq!(OverflowRows::place(2, Some(1), true, 1, Some(0)).cells, [Lead, Item(0)]);
        assert_eq!(OverflowRows::place(3, Some(usize::MAX), true, 5, Some(2)), OverflowRows::place(3, None, true, 5, Some(2)));
        assert_eq!(OverflowRows::place(2, Some(1), false, 9, Some(7)).cells, [Item(7), More(8)]);
    }
}
