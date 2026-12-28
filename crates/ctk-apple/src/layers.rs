use ctk_runtime::state::PopupSlot;
use ctk_scene::DrawableTarget;
use crate::presented::{ObservedMetalLayer, PresentationFeedback};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use std::cell::Cell;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_quartz_core::{CALayer, CALayerContentsGravity, CATransaction, kCAGravityBottomLeft, kCAGravityBottomRight, kCAGravityTopLeft, kCAGravityTopRight};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

pub(crate) struct LayerTree {
    lease: Arc<LayerLease>,
    attached: Cell<bool>,
    _main: MainThreadMarker,
}

struct LayerLease {
    canvas: Retained<ObservedMetalLayer>,
    tooltip: Retained<ObservedMetalLayer>,
    target: Arc<Mutex<DrawableTarget>>,
}

unsafe impl Send for LayerLease {}
unsafe impl Sync for LayerLease {}

#[derive(Clone)]
pub(crate) struct LayerHandles(Arc<LayerLease>);

impl LayerHandles {
    pub(crate) fn canvas(&self) -> *mut c_void {
        Retained::as_ptr(&self.0.canvas).cast_mut().cast()
    }

    pub(crate) fn canvas_target(&self) -> Arc<Mutex<DrawableTarget>> {
        Arc::clone(&self.0.target)
    }

    pub(crate) fn popup(&self, slot: PopupSlot) -> *mut c_void {
        let PopupSlot::Tooltip = slot;
        Retained::as_ptr(&self.0.tooltip).cast_mut().cast()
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

fn layer_gravity(layer: &CALayer, quarter_turns: u32) -> &'static CALayerContentsGravity {
    let corners = unsafe { [kCAGravityTopLeft, kCAGravityTopRight, kCAGravityBottomRight, kCAGravityBottomLeft] };
    corners[crate::placement::gravity_corner(quarter_turns, layer.contentsAreFlipped())]
}

impl LayerTree {
    pub(crate) fn new(main: MainThreadMarker, canvas_host: &CALayer, root: &CALayer, scale: f64) -> Self {
        let make = |parent: &CALayer, depth: f64, hidden: bool| {
            let layer = ObservedMetalLayer::new(Arc::default());
            layer.setMasksToBounds(true);
            layer.setContentsScale(scale);
            layer.setZPosition(depth);
            layer.setHidden(hidden);
            parent.addSublayer(&layer);
            layer.setContentsGravity(layer_gravity(&layer, 0));
            layer
        };
        let tree = without_animation_returning(|| LayerLease {
            canvas: make(canvas_host, 0.0, false),
            tooltip: make(root, 3.0, true),
            target: Arc::default(),
        });
        tree.canvas.setOpaque(true);
        Self { lease: Arc::new(tree), attached: Cell::new(true), _main: main }
    }

    pub(crate) fn handles(&self) -> LayerHandles {
        LayerHandles(Arc::clone(&self.lease))
    }

    pub(crate) fn feedback(&self) -> [Arc<PresentationFeedback>; 2] {
        [&self.lease.canvas, &self.lease.tooltip].map(|layer| layer.feedback())
    }

    pub(crate) fn detach(&self) {
        if !self.attached.replace(false) { return; }
        without_animation(|| {
            for layer in [&self.lease.canvas, &self.lease.tooltip] {
                layer.removeFromSuperlayer();
            }
        });
    }

    pub(crate) fn resize(&self, size: [f64; 2], scale: f64, quarter_turns: u32) {
        without_animation(|| {
            let bounds = rect([0.0, 0.0], size);
            if self.lease.canvas.frame() != bounds { self.lease.canvas.setFrame(bounds); }
            for layer in [&self.lease.canvas, &self.lease.tooltip] {
                layer.setContentsScale(scale);
            }
            self.lease.canvas.setContentsGravity(layer_gravity(&self.lease.canvas, quarter_turns));
        });
    }

    pub(crate) fn place_popup(&self, slot: PopupSlot, placement: Option<[f32; 4]>) {
        let PopupSlot::Tooltip = slot;
        let layer = &self.lease.tooltip;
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
                tooltip: ObservedMetalLayer::new(Arc::default()),
                target: Arc::default(),
            });
            let handles = LayerHandles(Arc::clone(&lease));
            let weak = Arc::downgrade(&lease);
            let expected = [handles.canvas(), handles.popup(PopupSlot::Tooltip)];
            drop(lease);
            assert!(weak.upgrade().is_some());
            assert_eq!(expected, [handles.canvas(), handles.popup(PopupSlot::Tooltip)]);
            drop(handles);
            assert!(weak.upgrade().is_none());
        });
    }
}
