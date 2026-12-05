const SWAPCHAIN_BUCKET_PX: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BucketedExtent {
    pub(crate) logical: [u32; 2],
    pub(crate) physical: [u32; 2],
    pub(crate) swapchain: [u32; 2],
}

impl BucketedExtent {
    pub(crate) fn from_logical(logical: [u32; 2], scale: f64) -> Self {
        let clamped_logical = [logical[0].max(1), logical[1].max(1)];
        let physical = ctk_scene::OutputScale::new(scale).physical_extent(clamped_logical);
        let swapchain = [bucket_dim(physical[0]), bucket_dim(physical[1])];
        Self {
            logical: clamped_logical,
            physical,
            swapchain,
        }
    }

    pub(crate) fn from_logical_sticky(
        logical: [u32; 2],
        scale: f64,
        previous: Option<Self>,
        allow_shrink: bool,
    ) -> Self {
        let base = Self::from_logical(logical, scale);
        let Some(prev) = previous else {
            return base;
        };
        let swapchain = if allow_shrink {
            [
                if prev.swapchain[0] > base.swapchain[0] + SWAPCHAIN_BUCKET_PX {
                    base.swapchain[0]
                } else {
                    prev.swapchain[0].max(base.swapchain[0])
                },
                if prev.swapchain[1] > base.swapchain[1] + SWAPCHAIN_BUCKET_PX {
                    base.swapchain[1]
                } else {
                    prev.swapchain[1].max(base.swapchain[1])
                },
            ]
        } else {
            [
                prev.swapchain[0].max(base.swapchain[0]),
                prev.swapchain[1].max(base.swapchain[1]),
            ]
        };
        Self {
            logical: base.logical,
            physical: base.physical,
            swapchain,
        }
    }

    pub(crate) fn needs_reconfigure(&self, previous: Option<Self>) -> bool {
        match previous {
            None => true,
            Some(prev) => prev.swapchain != self.swapchain,
        }
    }

    pub(crate) fn viewport_source(&self) -> (f64, f64, f64, f64) {
        (0.0, 0.0, self.physical[0] as f64, self.physical[1] as f64)
    }

    pub(crate) fn viewport_destination(&self) -> (i32, i32) {
        (self.logical[0] as i32, self.logical[1] as i32)
    }
}

fn bucket_dim(px: u32) -> u32 {
    px.max(1).div_ceil(SWAPCHAIN_BUCKET_PX) * SWAPCHAIN_BUCKET_PX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_configure_rounds_the_surface_extent_only() {
        for (factor, physical) in [(1.25, [125, 625]), (1.5, [150, 750]), (1.75, [175, 875])] {
            let extent = BucketedExtent::from_logical([100, 500], factor);
            assert_eq!(extent.physical, physical);
            assert_eq!(ctk_scene::OutputScale::new(factor).logical_extent(physical), [100, 500]);
        }
        assert_eq!(BucketedExtent::from_logical([5, 5], 1.3).physical, [7, 7]);
    }

    #[test]
    fn bucket_dim_rounds_up_to_128_px_multiples() {
        assert_eq!(bucket_dim(0), 128);
        assert_eq!(bucket_dim(1), 128);
        assert_eq!(bucket_dim(128), 128);
        assert_eq!(bucket_dim(129), 256);
        assert_eq!(bucket_dim(1100), 1152);
        assert_eq!(bucket_dim(2200), 2304);
    }

    #[test]
    fn resize_within_bucket_avoids_reconfigure_and_updates_viewport_crop() {
        let a = BucketedExtent::from_logical([1100, 760], 1.0);
        let b = BucketedExtent::from_logical([1140, 768], 1.0);
        let c = BucketedExtent::from_logical([1153, 768], 1.0);

        assert_eq!(a.swapchain, [1152, 768]);
        assert!(!b.needs_reconfigure(Some(a)));
        assert_eq!(b.viewport_source(), (0.0, 0.0, 1140.0, 768.0));
        assert_eq!(b.viewport_destination(), (1140, 768));

        assert!(c.needs_reconfigure(Some(b)));
        assert_eq!(c.swapchain, [1280, 768]);
    }

    #[test]
    fn hidpi_scale_crops_physical_source_to_logical_destination() {
        let extent = BucketedExtent::from_logical([1100, 760], 2.0);
        assert_eq!(extent.physical, [2200, 1520]);
        assert_eq!(extent.swapchain, [2304, 1536]);
        assert_eq!(extent.viewport_source(), (0.0, 0.0, 2200.0, 1520.0));
        assert_eq!(extent.viewport_destination(), (1100, 760));
    }

    #[test]
    fn sticky_buckets_avoid_shrinking_during_resize_oscillation() {
        let start = BucketedExtent::from_logical_sticky([1100, 760], 1.0, None, false);
        assert_eq!(start.swapchain, [1152, 768]);
        let grown = BucketedExtent::from_logical_sticky([1180, 810], 1.0, Some(start), false);
        assert_eq!(grown.swapchain, [1280, 896]);
        let smaller = BucketedExtent::from_logical_sticky([1020, 710], 1.0, Some(grown), false);
        assert_eq!(smaller.swapchain, [1280, 896]);
        assert!(!smaller.needs_reconfigure(Some(grown)));
        let shrunk_idle = BucketedExtent::from_logical_sticky([1020, 600], 1.0, Some(grown), true);
        assert_eq!(shrunk_idle.swapchain, [1024, 640]);
    }
}
