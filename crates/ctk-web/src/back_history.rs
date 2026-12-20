#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryEffect {
    None,
    Push,
    Pop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopstateOutcome {
    Ignored(HistoryEffect),
    NavigateBack,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WebBackHistory {
    navigable: bool,
    pushed: bool,
    suppress_pop: usize,
    pending_repush: bool,
}

impl WebBackHistory {
    pub(crate) fn from_existing_entry(has_marker: bool) -> Self {
        Self {
            navigable: false,
            pushed: has_marker,
            suppress_pop: 0,
            pending_repush: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn has_entry(&self) -> bool {
        self.pushed
    }

    pub(crate) fn set_navigable(&mut self, navigable: bool) -> HistoryEffect {
        self.navigable = navigable;
        self.pending_repush = false;
        if navigable && !self.pushed {
            if self.suppress_pop > 0 {
                return HistoryEffect::None;
            }
            self.pushed = true;
            HistoryEffect::Push
        } else if !navigable && self.pushed {
            self.pushed = false;
            self.suppress_pop += 1;
            HistoryEffect::Pop
        } else {
            HistoryEffect::None
        }
    }

    pub(crate) fn on_popstate(&mut self, has_marker: bool) -> PopstateOutcome {
        if self.suppress_pop > 0 {
            self.suppress_pop -= 1;
            if self.suppress_pop > 0 {
                return PopstateOutcome::Ignored(HistoryEffect::None);
            }
            self.pushed = has_marker;
            if self.navigable && !self.pushed {
                self.pushed = true;
                return PopstateOutcome::Ignored(HistoryEffect::Push);
            }
            if !self.navigable && self.pushed {
                self.pushed = false;
                self.suppress_pop += 1;
                return PopstateOutcome::Ignored(HistoryEffect::Pop);
            }
            return PopstateOutcome::Ignored(HistoryEffect::None);
        }
        if !self.pushed {
            if has_marker {
                if self.navigable {
                    self.pushed = true;
                    return PopstateOutcome::Ignored(HistoryEffect::None);
                }
                self.suppress_pop += 1;
                return PopstateOutcome::Ignored(HistoryEffect::Pop);
            }
            return PopstateOutcome::Ignored(HistoryEffect::None);
        }
        self.pushed = has_marker;
        self.pending_repush = self.navigable && !self.pushed;
        PopstateOutcome::NavigateBack
    }

    pub(crate) fn sync_after_back(&mut self) -> HistoryEffect {
        if self.pending_repush && self.navigable && !self.pushed && self.suppress_pop == 0 {
            self.pending_repush = false;
            self.pushed = true;
            HistoryEffect::Push
        } else {
            self.pending_repush = false;
            HistoryEffect::None
        }
    }

    pub(crate) fn on_unhandled(&mut self) -> HistoryEffect {
        self.pending_repush = false;
        self.navigable = false;
        HistoryEffect::None
    }

    pub(crate) fn reconcile_failed(&mut self, effect: HistoryEffect, has_marker: bool) {
        match effect {
            HistoryEffect::None => {}
            HistoryEffect::Push => {
                self.pushed = has_marker;
            }
            HistoryEffect::Pop => {
                self.suppress_pop = self.suppress_pop.saturating_sub(1);
                self.pushed = has_marker;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BrowserHistory {
        stack: Vec<bool>,
        pending_pops: usize,
        tracker: WebBackHistory,
    }

    impl BrowserHistory {
        fn new() -> Self {
            Self {
                stack: vec![false],
                pending_pops: 0,
                tracker: WebBackHistory::from_existing_entry(false),
            }
        }

        fn restored(markers: usize) -> Self {
            let mut stack = vec![false];
            stack.extend(std::iter::repeat_n(true, markers));
            let has_marker = markers > 0;
            Self {
                stack,
                pending_pops: 0,
                tracker: WebBackHistory::from_existing_entry(has_marker),
            }
        }

        fn entries(&self) -> usize {
            self.stack.iter().filter(|&&marked| marked).count()
        }

        fn current_marker(&self) -> bool {
            self.stack.last().copied().unwrap_or(false)
        }

        fn apply(&mut self, effect: HistoryEffect) {
            match effect {
                HistoryEffect::None => {}
                HistoryEffect::Push => self.stack.push(true),
                HistoryEffect::Pop => {
                    assert!(self.stack.len() > 1);
                    self.pending_pops += 1;
                }
            }
        }

        fn flush_pop(&mut self) -> bool {
            assert!(self.pending_pops > 0);
            assert!(self.stack.len() > 1);
            self.pending_pops -= 1;
            self.stack.pop();
            match self.tracker.on_popstate(self.current_marker()) {
                PopstateOutcome::Ignored(effect) => {
                    self.apply(effect);
                    false
                }
                PopstateOutcome::NavigateBack => true,
            }
        }

        fn flush_all_pops(&mut self) {
            while self.pending_pops > 0 {
                assert!(!self.flush_pop());
            }
        }

        fn set_navigable(&mut self, navigable: bool) {
            let effect = self.tracker.set_navigable(navigable);
            self.apply(effect);
            self.flush_all_pops();
        }

        fn set_navigable_async(&mut self, navigable: bool) {
            let effect = self.tracker.set_navigable(navigable);
            self.apply(effect);
        }

        fn user_back(&mut self) -> bool {
            if self.stack.len() <= 1 {
                return false;
            }
            self.stack.pop();
            match self.tracker.on_popstate(self.current_marker()) {
                PopstateOutcome::Ignored(effect) => {
                    self.apply(effect);
                    false
                }
                PopstateOutcome::NavigateBack => true,
            }
        }

        fn settle_after_back(&mut self, still_navigable: bool) {
            let effect = if still_navigable {
                self.tracker.sync_after_back()
            } else {
                self.tracker.set_navigable(false)
            };
            self.apply(effect);
            self.flush_all_pops();
        }
    }

    #[test]
    fn web_history_keeps_one_entry_across_drawing_sheet_back_back_and_gallery_root() {
        let mut h = BrowserHistory::new();
        h.set_navigable(false);
        assert_eq!(h.entries(), 0);

        h.set_navigable(true);
        assert_eq!(h.entries(), 1);

        h.set_navigable(true);
        assert_eq!(h.entries(), 1);

        assert!(h.user_back());
        assert_eq!(h.entries(), 0);
        h.settle_after_back(true);
        assert_eq!(h.entries(), 1);

        assert!(h.user_back());
        assert_eq!(h.entries(), 0);
        h.settle_after_back(false);
        assert_eq!(h.entries(), 0);

        assert!(!h.user_back());
    }

    #[test]
    fn leaving_drawing_by_button_pops_sentinel_without_firing_back() {
        let mut h = BrowserHistory::new();
        h.set_navigable(true);
        assert_eq!(h.entries(), 1);
        h.set_navigable(false);
        assert_eq!(h.entries(), 0);
        assert!(!h.tracker.has_entry());
    }

    #[test]
    fn restored_tab_with_marker_reconciles_without_pushing_duplicate() {
        let mut drawing = BrowserHistory::restored(1);
        drawing.set_navigable(true);
        assert_eq!(drawing.entries(), 1);
        assert!(drawing.tracker.has_entry());
        assert!(drawing.user_back());
        assert_eq!(drawing.entries(), 0);

        let mut gallery = BrowserHistory::restored(1);
        gallery.set_navigable(false);
        assert_eq!(gallery.entries(), 0);
        assert!(!gallery.tracker.has_entry());

        let mut duplicated = BrowserHistory::restored(2);
        duplicated.set_navigable(false);
        assert_eq!(duplicated.entries(), 0);
        assert!(!duplicated.tracker.has_entry());
    }

    #[test]
    fn push_while_pop_pending_defers_until_popstate_completes() {
        let mut h = BrowserHistory::new();
        h.set_navigable(true);
        assert_eq!(h.entries(), 1);

        h.set_navigable_async(false);
        assert_eq!(h.pending_pops, 1);
        assert_eq!(h.entries(), 1);

        h.set_navigable_async(true);
        assert_eq!(h.entries(), 1);
        assert!(!h.tracker.has_entry());

        assert!(!h.flush_pop());
        assert_eq!(h.pending_pops, 0);
        assert_eq!(h.entries(), 1);
        assert!(h.tracker.has_entry());

        h.set_navigable_async(false);
        assert_eq!(h.pending_pops, 1);
        h.set_navigable_async(true);
        h.set_navigable_async(false);
        assert_eq!(h.pending_pops, 1);
        assert!(!h.flush_pop());
        assert_eq!(h.entries(), 0);
        assert!(!h.tracker.has_entry());
    }

    #[test]
    fn failed_push_or_pop_reconciles_without_backing_out_of_site() {
        let mut h = BrowserHistory::new();
        let effect = h.tracker.set_navigable(true);
        assert_eq!(effect, HistoryEffect::Push);
        h.tracker.reconcile_failed(effect, h.current_marker());
        assert_eq!(h.entries(), 0);
        assert!(!h.tracker.has_entry());
        assert_eq!(h.tracker.set_navigable(false), HistoryEffect::None);
        assert_eq!(h.pending_pops, 0);

        h.set_navigable(true);
        assert_eq!(h.entries(), 1);
        assert!(h.tracker.has_entry());

        let pop_when_missing = h.tracker.set_navigable(false);
        assert_eq!(pop_when_missing, HistoryEffect::Pop);
        h.stack.pop();
        h.tracker.reconcile_failed(pop_when_missing, h.current_marker());
        assert!(!h.tracker.has_entry());
        assert_eq!(h.tracker.set_navigable(true), HistoryEffect::Push);
        h.stack.push(true);

        let pop_throw = h.tracker.set_navigable(false);
        assert_eq!(pop_throw, HistoryEffect::Pop);
        h.tracker.reconcile_failed(pop_throw, h.current_marker());
        assert!(h.tracker.has_entry());
        assert_eq!(h.tracker.set_navigable(true), HistoryEffect::None);
        assert_eq!(h.entries(), 1);
        h.set_navigable(false);
        assert_eq!(h.entries(), 0);
        assert!(!h.tracker.has_entry());
    }
}
