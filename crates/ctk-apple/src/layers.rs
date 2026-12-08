use ctk_runtime::state::PopupSlot;
use crate::presented::{ObservedMetalLayer, PresentationFeedback};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use std::cell::Cell;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_quartz_core::{CALayer, CATransaction, kCAGravityBottomLeft, kCAGravityTopLeft};
use std::ffi::c_void;
use std::sync::Arc;

pub(crate) struct LayerTree {
    lease: Arc<LayerLease>,
    attached: Cell<bool>,
    _main: MainThreadMarker,
}

struct LayerLease {
    canvas: Retained<ObservedMetalLayer>,
    menu: Retained<ObservedMetalLayer>,
    tooltip: Retained<ObservedMetalLayer>,
}

unsafe impl Send for LayerLease {}
unsafe impl Sync for LayerLease {}

#[derive(Clone)]
pub(crate) struct LayerHandles(Arc<LayerLease>);

impl LayerHandles {
    pub(crate) fn canvas(&self) -> *mut c_void {
        Retained::as_ptr(&self.0.canvas).cast_mut().cast()
    }

    pub(crate) fn popup(&self, slot: PopupSlot) -> *mut c_void {
        let layer = match slot {
            PopupSlot::Menu => &self.0.menu,
            PopupSlot::Tooltip => &self.0.tooltip,
        };
        Retained::as_ptr(layer).cast_mut().cast()
    }
}

fn without_animation(apply: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    apply();
    CATransaction::commit();
}

fn rect(origin: [f64; 2], size: [f64; 2]) -> CGRect {
    CGRect::new(CGPoint::new(origin[0], origin[1]), CGSize::new(size[0], size[1]))
}

impl LayerTree {
    pub(crate) fn new(main: MainThreadMarker, host: &CALayer, scale: f64) -> Self {
        let make = |depth: f64, hidden: bool| {
            let layer = ObservedMetalLayer::new(Arc::default());
            layer.setMasksToBounds(true);
            layer.setContentsScale(scale);
            layer.setZPosition(depth);
            layer.setHidden(hidden);
            host.addSublayer(&layer);
            let visual_top_left = unsafe { if layer.contentsAreFlipped() { kCAGravityBottomLeft } else { kCAGravityTopLeft } };
            layer.setContentsGravity(visual_top_left);
            layer
        };
        let tree = without_animation_returning(|| LayerLease {
            canvas: make(0.0, false),
            menu: make(2.0, true),
            tooltip: make(3.0, true),
        });
        tree.canvas.setOpaque(true);
        Self { lease: Arc::new(tree), attached: Cell::new(true), _main: main }
    }

    pub(crate) fn handles(&self) -> LayerHandles {
        LayerHandles(Arc::clone(&self.lease))
    }

    pub(crate) fn feedback(&self) -> [Arc<PresentationFeedback>; 3] {
        [&self.lease.canvas, &self.lease.menu, &self.lease.tooltip].map(|layer| layer.feedback())
    }

    pub(crate) fn detach(&self) {
        if !self.attached.replace(false) { return; }
        without_animation(|| {
            for layer in [&self.lease.canvas, &self.lease.menu, &self.lease.tooltip] {
                layer.removeFromSuperlayer();
            }
        });
    }

    pub(crate) fn resize(&self, size: [f64; 2], scale: f64) {
        without_animation(|| {
            self.lease.canvas.setFrame(rect([0.0, 0.0], size));
            for layer in [&self.lease.canvas, &self.lease.menu, &self.lease.tooltip] {
                layer.setContentsScale(scale);
            }
        });
    }

    pub(crate) fn place_popup(&self, slot: PopupSlot, placement: Option<[f32; 4]>) {
        let layer = match slot {
            PopupSlot::Menu => &self.lease.menu,
            PopupSlot::Tooltip => &self.lease.tooltip,
        };
        without_animation(|| match placement {
            Some([x, y, w, h]) => {
                layer.setFrame(rect([f64::from(x), f64::from(y)], [f64::from(w), f64::from(h)]));
                layer.setHidden(false);
            }
            None => layer.setHidden(true),
        });
    }
}

fn without_animation_returning<T>(build: impl FnOnce() -> T) -> T {
    let mut built = None;
    without_animation(|| built = Some(build()));
    built.unwrap()
}

impl Drop for LayerTree {
    fn drop(&mut self) { self.detach(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_handles_retain_every_layer_independently_of_the_window_owner() {
        objc2::rc::autoreleasepool(|_| {
            let lease = Arc::new(LayerLease {
                canvas: ObservedMetalLayer::new(Arc::default()),
                menu: ObservedMetalLayer::new(Arc::default()),
                tooltip: ObservedMetalLayer::new(Arc::default()),
            });
            let handles = LayerHandles(Arc::clone(&lease));
            let weak = Arc::downgrade(&lease);
            let expected = [handles.canvas(), handles.popup(PopupSlot::Menu), handles.popup(PopupSlot::Tooltip)];
            drop(lease);
            assert!(weak.upgrade().is_some());
            assert_eq!(expected, [handles.canvas(), handles.popup(PopupSlot::Menu), handles.popup(PopupSlot::Tooltip)]);
            drop(handles);
            assert!(weak.upgrade().is_none());
        });
    }
}
