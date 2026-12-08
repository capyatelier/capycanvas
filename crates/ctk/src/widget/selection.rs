use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionModel<K: Ord> {
    selected: BTreeSet<K>,
    anchor: Option<K>,
    active: Option<K>,
}

impl<K: Ord + Clone> SelectionModel<K> {
    pub fn new() -> Self {
        Self {
            selected: BTreeSet::new(),
            anchor: None,
            active: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.selected.contains(key)
    }

    pub fn active(&self) -> Option<&K> {
        self.active.as_ref()
    }

    pub fn anchor(&self) -> Option<&K> {
        self.anchor.as_ref()
    }

    pub fn iter(&self) -> impl Iterator<Item = &K> {
        self.selected.iter()
    }

    pub fn select_single(&mut self, key: K) {
        self.selected.clear();
        self.selected.insert(key.clone());
        self.anchor = Some(key.clone());
        self.active = Some(key);
    }

    pub fn toggle(&mut self, key: K) -> bool {
        let added = if self.selected.remove(&key) {
            false
        } else {
            self.selected.insert(key.clone());
            true
        };
        self.anchor = Some(key.clone());
        self.active = Some(key);
        added
    }

    pub fn select_range(&mut self, ordered: &[K], target: &K, additive: bool) {
        let Some(target_idx) = ordered.iter().position(|item| item == target) else {
            return;
        };
        let anchor_idx = self
            .anchor
            .as_ref()
            .and_then(|anchor| ordered.iter().position(|item| item == anchor))
            .unwrap_or(target_idx);
        if !additive {
            self.selected.clear();
        }
        let (start, end) = if anchor_idx <= target_idx {
            (anchor_idx, target_idx)
        } else {
            (target_idx, anchor_idx)
        };
        for item in &ordered[start..=end] {
            self.selected.insert(item.clone());
        }
        if self.anchor.is_none() {
            self.anchor = Some(ordered[anchor_idx].clone());
        }
        self.active = Some(target.clone());
    }

    pub fn select_all(&mut self, keys: impl IntoIterator<Item = K>) {
        self.selected.clear();
        for key in keys {
            self.selected.insert(key);
        }
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.active = None;
    }

    pub fn prune(&mut self, live: &BTreeSet<K>) {
        self.selected.retain(|item| live.contains(item));
        if self.anchor.as_ref().is_some_and(|key| !live.contains(key)) {
            self.anchor = None;
        }
        if self.active.as_ref().is_some_and(|key| !live.contains(key)) {
            self.active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_model_handles_single_toggle_range_and_prune() {
        let mut model = SelectionModel::new();
        let items = vec![10, 20, 30, 40, 50];

        model.select_single(20);
        assert_eq!(model.len(), 1);
        assert!(model.contains(&20));

        model.select_range(&items, &40, false);
        assert_eq!(model.iter().copied().collect::<Vec<_>>(), vec![20, 30, 40]);

        assert!(!model.toggle(30));
        assert_eq!(model.iter().copied().collect::<Vec<_>>(), vec![20, 40]);

        model.select_all(items.iter().copied());
        assert_eq!(model.len(), 5);

        let live: BTreeSet<i32> = [20, 50].into_iter().collect();
        model.prune(&live);
        assert_eq!(model.iter().copied().collect::<Vec<_>>(), vec![20, 50]);

        model.clear();
        assert!(model.is_empty());
    }
}
