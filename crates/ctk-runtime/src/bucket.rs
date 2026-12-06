use crate::state::SurfaceSize;

const SWAPCHAIN_BUCKET_PX: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BucketedExtent {
    pub(crate) logical: [u32; 2],
    pub(crate) physical: [u32; 2],
    pub(crate) swapchain: [u32; 2],
}

impl BucketedExtent {
    pub(crate) fn from_size(size: SurfaceSize, scale: f64) -> Self {
        let scale = ctk::OutputScale::new(scale);
        let logical = size.logical_size(scale).map(|n| n.max(1));
        let physical = size.physical_extent(scale);
        let swapchain = [bucket_dim(physical[0]), bucket_dim(physical[1])];
        Self {
            logical,
            physical,
            swapchain,
        }
    }

    pub(crate) fn fitted(self, crops_swapchain: bool, previous: Option<Self>, allow_shrink: bool) -> Self {
        if crops_swapchain {
            self.sticky(previous, allow_shrink)
        } else {
            Self { swapchain: self.physical, ..self }
        }
    }

    pub(crate) fn sticky(self, previous: Option<Self>, allow_shrink: bool) -> Self {
        let Some(prev) = previous else {
            return self;
        };
        let swapchain = if allow_shrink {
            [
                if prev.swapchain[0] > self.swapchain[0] + SWAPCHAIN_BUCKET_PX {
                    self.swapchain[0]
                } else {
                    prev.swapchain[0].max(self.swapchain[0])
                },
                if prev.swapchain[1] > self.swapchain[1] + SWAPCHAIN_BUCKET_PX {
                    self.swapchain[1]
                } else {
                    prev.swapchain[1].max(self.swapchain[1])
                },
            ]
        } else {
            [
                prev.swapchain[0].max(self.swapchain[0]),
                prev.swapchain[1].max(self.swapchain[1]),
            ]
        };
        Self { swapchain, ..self }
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
            let extent = BucketedExtent::from_size(SurfaceSize::Logical([100, 500]), factor);
            assert_eq!(extent.physical, physical);
            assert_eq!(ctk::OutputScale::new(factor).logical_extent(physical), [100, 500]);
        }
        assert_eq!(BucketedExtent::from_size(SurfaceSize::Logical([5, 5]), 1.3).physical, [7, 7]);
        let boundary = BucketedExtent::from_size(SurfaceSize::Physical([1024, 769]), 1.5);
        let next = BucketedExtent::from_size(SurfaceSize::Physical([1025, 769]), 1.5).sticky(Some(boundary), false);
        assert_eq!(boundary.logical, next.logical);
        assert_eq!(boundary.swapchain, [1024, 896]);
        assert!(next.needs_reconfigure(Some(boundary)));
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
        let a = BucketedExtent::from_size(SurfaceSize::Logical([1100, 760]), 1.0);
        let b = BucketedExtent::from_size(SurfaceSize::Logical([1140, 768]), 1.0);
        let c = BucketedExtent::from_size(SurfaceSize::Logical([1153, 768]), 1.0);

        assert_eq!(a.swapchain, [1152, 768]);
        assert!(!b.needs_reconfigure(Some(a)));
        assert_eq!(b.viewport_source(), (0.0, 0.0, 1140.0, 768.0));
        assert_eq!(b.viewport_destination(), (1140, 768));

        assert!(c.needs_reconfigure(Some(b)));
        assert_eq!(c.swapchain, [1280, 768]);
    }

    #[test]
    fn hidpi_scale_crops_physical_source_to_logical_destination() {
        let extent = BucketedExtent::from_size(SurfaceSize::Logical([1100, 760]), 2.0);
        assert_eq!(extent.physical, [2200, 1520]);
        assert_eq!(extent.swapchain, [2304, 1536]);
        assert_eq!(extent.viewport_source(), (0.0, 0.0, 2200.0, 1520.0));
        assert_eq!(extent.viewport_destination(), (1100, 760));
    }

    #[test]
    fn sticky_buckets_avoid_shrinking_during_resize_oscillation() {
        let start = BucketedExtent::from_size(SurfaceSize::Logical([1100, 760]), 1.0).sticky(None, false);
        assert_eq!(start.swapchain, [1152, 768]);
        let grown = BucketedExtent::from_size(SurfaceSize::Logical([1180, 810]), 1.0).sticky(Some(start), false);
        assert_eq!(grown.swapchain, [1280, 896]);
        let smaller = BucketedExtent::from_size(SurfaceSize::Logical([1020, 710]), 1.0).sticky(Some(grown), false);
        assert_eq!(smaller.swapchain, [1280, 896]);
        assert!(!smaller.needs_reconfigure(Some(grown)));
        let shrunk_idle = BucketedExtent::from_size(SurfaceSize::Logical([1020, 600]), 1.0).sticky(Some(grown), true);
        assert_eq!(shrunk_idle.swapchain, [1024, 640]);
    }

    #[test]
    fn surfaces_without_cropping_size_the_swapchain_to_the_exact_physical_extent() {
        let start = BucketedExtent::from_size(SurfaceSize::Logical([1100, 760]), 2.0).fitted(false, None, false);
        assert_eq!(start.swapchain, [2200, 1520]);
        let smaller = BucketedExtent::from_size(SurfaceSize::Logical([760, 1100]), 2.0).fitted(false, Some(start), false);
        assert_eq!(smaller.swapchain, [1520, 2200]);
        assert!(smaller.needs_reconfigure(Some(start)));
    }
}
