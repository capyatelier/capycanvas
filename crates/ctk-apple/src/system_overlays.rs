#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceIdiom {
    Unspecified,
    Pad,
    Other,
}

impl DeviceIdiom {
    pub(crate) const fn resolve(trait_idiom: Self, device_idiom: Self) -> Self {
        match trait_idiom {
            Self::Unspecified => device_idiom,
            idiom => idiom,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeferredEdges(u8);

impl DeferredEdges {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const TOP: Self = Self(1 << 0);
    pub(crate) const LEFT: Self = Self(1 << 1);
    pub(crate) const BOTTOM: Self = Self(1 << 2);
    pub(crate) const RIGHT: Self = Self(1 << 3);

    pub(crate) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[cfg(test)]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[cfg(test)]
    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SystemOverlayPolicy {
    pub(crate) prefers_status_bar_hidden: bool,
    pub(crate) prefers_home_indicator_auto_hidden: bool,
    pub(crate) deferred_screen_edges: DeferredEdges,
}

impl SystemOverlayPolicy {
    pub(crate) const fn for_idiom(idiom: DeviceIdiom) -> Self {
        Self {
            prefers_status_bar_hidden: true,
            prefers_home_indicator_auto_hidden: true,
            deferred_screen_edges: match idiom {
                DeviceIdiom::Pad => DeferredEdges::TOP,
                DeviceIdiom::Unspecified | DeviceIdiom::Other => DeferredEdges::NONE,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipad_hides_system_overlays_and_defers_only_top_edge() {
        let policy = SystemOverlayPolicy::for_idiom(DeviceIdiom::Pad);
        assert!(policy.prefers_status_bar_hidden);
        assert!(policy.prefers_home_indicator_auto_hidden);
        assert_eq!(policy.deferred_screen_edges, DeferredEdges::TOP);
        assert!(policy.deferred_screen_edges.contains(DeferredEdges::TOP));
        assert!(!policy.deferred_screen_edges.contains(DeferredEdges::BOTTOM));
        assert!(!policy.deferred_screen_edges.contains(DeferredEdges::LEFT));
        assert!(!policy.deferred_screen_edges.contains(DeferredEdges::RIGHT));
    }

    #[test]
    fn non_pad_hides_system_overlays_without_deferring_edges() {
        for idiom in [DeviceIdiom::Other, DeviceIdiom::Unspecified] {
            let policy = SystemOverlayPolicy::for_idiom(idiom);
            assert!(policy.prefers_status_bar_hidden);
            assert!(policy.prefers_home_indicator_auto_hidden);
            assert!(policy.deferred_screen_edges.is_empty());
            assert_eq!(policy.deferred_screen_edges, DeferredEdges::NONE);
        }
    }

    #[test]
    fn device_idiom_prefers_trait_collection_and_falls_back_when_unspecified() {
        assert_eq!(
            DeviceIdiom::resolve(DeviceIdiom::Pad, DeviceIdiom::Other),
            DeviceIdiom::Pad
        );
        assert_eq!(
            DeviceIdiom::resolve(DeviceIdiom::Other, DeviceIdiom::Pad),
            DeviceIdiom::Other
        );
        assert_eq!(
            DeviceIdiom::resolve(DeviceIdiom::Unspecified, DeviceIdiom::Pad),
            DeviceIdiom::Pad
        );
        assert_eq!(
            DeviceIdiom::resolve(DeviceIdiom::Unspecified, DeviceIdiom::Other),
            DeviceIdiom::Other
        );
        assert_eq!(
            DeviceIdiom::resolve(DeviceIdiom::Unspecified, DeviceIdiom::Unspecified),
            DeviceIdiom::Unspecified
        );
    }

    #[test]
    fn deferred_edges_bitmask_combines_distinct_edges() {
        let combined = DeferredEdges::TOP.union(DeferredEdges::LEFT);
        assert!(combined.contains(DeferredEdges::TOP));
        assert!(combined.contains(DeferredEdges::LEFT));
        assert!(!combined.contains(DeferredEdges::BOTTOM));
        assert!(!combined.contains(DeferredEdges::RIGHT));
        assert!(!combined.is_empty());
    }
}
