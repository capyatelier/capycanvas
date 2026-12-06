use ctk_runtime::state::PopupSlot;
use crate::presented::{ObservedMetalLayer, PresentationFeedback};
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_quartz_core::{CALayer, CATransaction, kCAGravityBottomLeft, kCAGravityTopLeft};
use std::ffi::c_void;
use std::sync::Arc;

pub(crate) struct LayerTree {
    canvas: Retained<ObservedMetalLayer>,
    chrome: Retained<ObservedMetalLayer>,
    menu: Retained<ObservedMetalLayer>,
    tooltip: Retained<ObservedMetalLayer>,
}

#[derive(Clone, Copy)]
pub(crate) struct LayerHandles {
    canvas: usize,
    chrome: usize,
    menu: usize,
    tooltip: usize,
}

impl LayerHandles {
    pub(crate) fn canvas(self) -> *mut c_void {
        self.canvas as *mut c_void
    }

    pub(crate) fn chrome(self) -> *mut c_void {
        self.chrome as *mut c_void
    }

    pub(crate) fn popup(self, slot: PopupSlot) -> *mut c_void {
        (match slot {
            PopupSlot::Menu => self.menu,
            PopupSlot::Tooltip => self.tooltip,
        }) as *mut c_void
    }
}

pub(crate) struct CanvasLayerLease(#[allow(dead_code)] Retained<ObservedMetalLayer>);

unsafe impl Send for CanvasLayerLease {}
unsafe impl Sync for CanvasLayerLease {}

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
    pub(crate) fn new(host: &CALayer, scale: f64) -> Self {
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
        let tree = without_animation_returning(|| Self {
            canvas: make(0.0, false),
            chrome: make(1.0, false),
            menu: make(2.0, true),
            tooltip: make(3.0, true),
        });
        tree.canvas.setOpaque(true);
        tree
    }

    pub(crate) fn handles(&self) -> LayerHandles {
        let raw = |layer: &Retained<ObservedMetalLayer>| Retained::as_ptr(layer) as usize;
        LayerHandles { canvas: raw(&self.canvas), chrome: raw(&self.chrome), menu: raw(&self.menu), tooltip: raw(&self.tooltip) }
    }

    pub(crate) fn feedback(&self) -> [Arc<PresentationFeedback>; 4] {
        [&self.canvas, &self.chrome, &self.menu, &self.tooltip].map(|layer| layer.feedback())
    }

    pub(crate) fn canvas_lease(&self) -> CanvasLayerLease {
        CanvasLayerLease(self.canvas.clone())
    }

    pub(crate) fn resize(&self, size: [f64; 2], scale: f64) {
        without_animation(|| {
            for layer in [&self.canvas, &self.chrome] {
                layer.setFrame(rect([0.0, 0.0], size));
            }
            for layer in [&self.canvas, &self.chrome, &self.menu, &self.tooltip] {
                layer.setContentsScale(scale);
            }
        });
    }

    pub(crate) fn place_popup(&self, slot: PopupSlot, placement: Option<[f32; 4]>) {
        let layer = match slot {
            PopupSlot::Menu => &self.menu,
            PopupSlot::Tooltip => &self.tooltip,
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
