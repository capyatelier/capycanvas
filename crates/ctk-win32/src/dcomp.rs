use std::ffi::c_void;

use ctk_runtime::state::PopupSlot;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice3, IDCompositionDesktopDevice, IDCompositionTarget,
    IDCompositionVisual, IDCompositionVisual2,
};
use windows::core::Interface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisualRole {
    Content,
    TooltipPopup,
}

pub(crate) struct DCompTree {
    device: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    _root: IDCompositionVisual2,
    content: IDCompositionVisual2,
    tooltip_popup: IDCompositionVisual2,
    tooltip: crate::protocol::TooltipVisualState,
    dirty: bool,
}

unsafe impl Send for DCompTree {}

impl DCompTree {
    pub(crate) fn new(hwnd: HWND) -> Result<Self, String> {
        let device: IDCompositionDesktopDevice = unsafe { DCompositionCreateDevice3(None) }
            .map_err(|e| format!("DCompositionCreateDevice3 failed: {e}"))?;
        let target = unsafe { device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?;
        let root = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(root) failed: {e}"))?;
        let content = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(content) failed: {e}"))?;
        let tooltip_popup = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(tooltip_popup) failed: {e}"))?;

        let content_v: IDCompositionVisual = content
            .cast()
            .map_err(|e| format!("cast content visual failed: {e}"))?;
        let tooltip_v: IDCompositionVisual = tooltip_popup
            .cast()
            .map_err(|e| format!("cast tooltip visual failed: {e}"))?;

        unsafe {
            root.AddVisual(&content_v, false, None)
                .map_err(|e| format!("AddVisual(content) failed: {e}"))?;
            root.AddVisual(&tooltip_v, true, Some(&content_v))
                .map_err(|e| format!("AddVisual(tooltip) failed: {e}"))?;
            let zero_clip = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            };
            let _ = tooltip_v.SetClip2(&zero_clip);
            target
                .SetRoot(&root)
                .map_err(|e| format!("SetRoot failed: {e}"))?;
            device
                .Commit()
                .map_err(|e| format!("initial DComp Commit failed: {e}"))?;
        }

        Ok(Self {
            device,
            _target: target,
            _root: root,
            content,
            tooltip_popup,
            tooltip: crate::protocol::TooltipVisualState::default(),
            dirty: false,
        })
    }

    fn visual(&self, role: VisualRole) -> &IDCompositionVisual2 {
        match role {
            VisualRole::Content => &self.content,
            VisualRole::TooltipPopup => &self.tooltip_popup,
        }
    }

    pub(crate) fn visual_raw(&self, role: VisualRole) -> *mut c_void {
        self.visual(role).as_raw()
    }

    pub(crate) fn set_clip(
        &mut self,
        role: VisualRole,
        width: f32,
        height: f32,
    ) -> Result<(), String> {
        let rect = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: width.max(0.0),
            bottom: height.max(0.0),
        };
        unsafe { self.visual(role).SetClip2(&rect) }
            .map_err(|e| format!("SetClip2({role:?}) failed: {e}"))?;
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn set_popup_placement(
        &mut self,
        slot: PopupSlot,
        offset_phys: [f32; 2],
        size_phys: [f32; 2],
        visible: bool,
    ) -> Result<(), String> {
        let PopupSlot::Tooltip = slot;
        let clip = self.tooltip.place(size_phys, visible);
        let visual = self.visual(VisualRole::TooltipPopup);
        unsafe {
            visual
                .SetOffsetX2(offset_phys[0])
                .map_err(|e| format!("SetOffsetX2 failed: {e}"))?;
            visual
                .SetOffsetY2(offset_phys[1])
                .map_err(|e| format!("SetOffsetY2 failed: {e}"))?;
            let rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: clip[0],
                bottom: clip[1],
            };
            visual
                .SetClip2(&rect)
                .map_err(|e| format!("SetClip2(popup) failed: {e}"))?;
        }
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn set_popup_viewport_clip(
        &mut self,
        slot: PopupSlot,
        width: f32,
        height: f32,
    ) -> Result<(), String> {
        let PopupSlot::Tooltip = slot;
        let Some([w, h]) = self.tooltip.render_clip(width, height) else {
            return Ok(());
        };
        self.set_clip(VisualRole::TooltipPopup, w, h)
    }

    pub(crate) fn commit(&mut self) -> Result<(), String> {
        unsafe { self.device.Commit() }.map_err(|e| format!("DComp Commit failed: {e}"))?;
        self.dirty = false;
        Ok(())
    }

    pub(crate) fn commit_if_dirty(&mut self) -> Result<(), String> {
        if self.dirty {
            self.commit()?;
        }
        Ok(())
    }
}
