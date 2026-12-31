use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{LibraryKey, LibrarySource, SetKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupRow { Set(SetKey), Brush(u32) }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowGroup<T> { pub rows: BTreeSet<T>, from: Option<T> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LibraryGroup { Sets(RowGroup<SetKey>), Brushes(RowGroup<u32>) }

pub(crate) type ShownList = (LibrarySource, Option<LibraryKey>);

pub(crate) fn rows_between<T: Copy + PartialEq>(shown: &[T], from: Option<T>, to: T) -> Option<(&[T], T)> {
    let place = |row: T| shown.iter().position(|&shown| shown == row);
    let end = place(to)?;
    let start = from.and_then(place).unwrap_or(end);
    Some((&shown[start.min(end)..=start.max(end)], shown[start]))
}

impl<T: Copy + Ord> RowGroup<T> {
    pub fn choose(group: Option<Self>, shown: &[T], clicked: Option<T>, row: T, extend: bool) -> Option<Self> {
        let started = group.is_some();
        let mut group = group.unwrap_or_else(|| Self { rows: clicked.into_iter().collect(), from: clicked });
        if extend && let Some((rows, from)) = rows_between(shown, group.from, row) {
            return Some(Self { rows: rows.iter().copied().collect(), from: Some(from) });
        }
        if !group.rows.insert(row) && started { group.rows.remove(&row); }
        group.from = Some(row);
        (!group.rows.is_empty()).then_some(group)
    }

    pub fn keep(mut self, shown: impl Iterator<Item = T>) -> Option<Self> {
        let shown: BTreeSet<T> = shown.collect();
        self.rows.retain(|row| shown.contains(row));
        (!self.rows.is_empty()).then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(group: &RowGroup<u32>) -> Vec<u32> { group.rows.iter().copied().collect() }

    #[test]
    fn a_click_adds_or_takes_away_and_shift_takes_all_between() {
        let shown = [1, 2, 3, 4, 5, 6];
        let choose = |group, row, extend| RowGroup::choose(group, &shown, Some(2), row, extend).unwrap();
        let two = choose(None, 4, false);
        assert_eq!(rows(&two), [2, 4], "the row clicked before counts");
        assert_eq!(rows(&choose(None, 2, false)), [2], "also when it is clicked again");
        assert_eq!(rows(&RowGroup::choose(None, &shown, None, 4, false).unwrap()), [4], "else only what is picked");
        assert_eq!(rows(&choose(Some(two.clone()), 2, false)), [4]);
        let range = choose(Some(two.clone()), 6, true);
        assert_eq!(rows(&range), [4, 5, 6], "from the row clicked last");
        assert_eq!(rows(&choose(Some(range), 1, true)), [1, 2, 3, 4], "the start stays");
        assert_eq!(rows(&choose(None, 5, true)), [2, 3, 4, 5]);
        let alone = RowGroup::choose(None, &shown, None, 5, true).unwrap();
        assert_eq!(rows(&alone), [5]);
        assert_eq!(RowGroup::choose(Some(alone), &shown, None, 5, false), None);
        assert_eq!(two.clone().keep([4, 9].into_iter()).map(|group| rows(&group)), Some(vec![4]));
        assert_eq!(two.keep([9].into_iter()), None);
    }
}
