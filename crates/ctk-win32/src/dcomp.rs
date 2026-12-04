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
    Ui,
    MenuPopup,
    TooltipPopup,
}

pub(crate) struct DCompTree {
    device: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    _root: IDCompositionVisual2,
    content: IDCompositionVisual2,
    ui: IDCompositionVisual2,
    menu_popup: IDCompositionVisual2,
    tooltip_popup: IDCompositionVisual2,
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
        let ui = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(ui) failed: {e}"))?;
        let menu_popup = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(menu_popup) failed: {e}"))?;
        let tooltip_popup = unsafe { device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(tooltip_popup) failed: {e}"))?;

        let content_v: IDCompositionVisual = content
            .cast()
            .map_err(|e| format!("cast content visual failed: {e}"))?;
        let ui_v: IDCompositionVisual = ui
            .cast()
            .map_err(|e| format!("cast ui visual failed: {e}"))?;
        let menu_v: IDCompositionVisual = menu_popup
            .cast()
            .map_err(|e| format!("cast menu visual failed: {e}"))?;
        let tooltip_v: IDCompositionVisual = tooltip_popup
            .cast()
            .map_err(|e| format!("cast tooltip visual failed: {e}"))?;

        unsafe {
            root.AddVisual(&content_v, false, None)
                .map_err(|e| format!("AddVisual(content) failed: {e}"))?;
            root.AddVisual(&ui_v, true, Some(&content_v))
                .map_err(|e| format!("AddVisual(ui) failed: {e}"))?;
            root.AddVisual(&menu_v, true, Some(&ui_v))
                .map_err(|e| format!("AddVisual(menu) failed: {e}"))?;
            root.AddVisual(&tooltip_v, true, Some(&menu_v))
                .map_err(|e| format!("AddVisual(tooltip) failed: {e}"))?;
            let zero_clip = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            };
            let _ = menu_v.SetClip2(&zero_clip);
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
            ui,
            menu_popup,
            tooltip_popup,
            dirty: false,
        })
    }

    fn visual(&self, role: VisualRole) -> &IDCompositionVisual2 {
        match role {
            VisualRole::Content => &self.content,
            VisualRole::Ui => &self.ui,
            VisualRole::MenuPopup => &self.menu_popup,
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
        let role = match slot {
            PopupSlot::Menu => VisualRole::MenuPopup,
            PopupSlot::Tooltip => VisualRole::TooltipPopup,
        };
        let visual = self.visual(role);
        unsafe {
            visual
                .SetOffsetX2(offset_phys[0])
                .map_err(|e| format!("SetOffsetX2 failed: {e}"))?;
            visual
                .SetOffsetY2(offset_phys[1])
                .map_err(|e| format!("SetOffsetY2 failed: {e}"))?;
            let rect = if visible {
                D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: size_phys[0].max(0.0),
                    bottom: size_phys[1].max(0.0),
                }
            } else {
                D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                }
            };
            visual
                .SetClip2(&rect)
                .map_err(|e| format!("SetClip2(popup) failed: {e}"))?;
        }
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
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
