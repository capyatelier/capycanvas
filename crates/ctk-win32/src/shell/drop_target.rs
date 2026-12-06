use std::cell::{Cell, RefCell};

use ctk_runtime::router::RouterInput;
use ctk_runtime::services::{DataKinds, DragSession, DropPhase, FileHandle};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{GWLP_USERDATA, GetWindowLongPtrW};
use windows::core::{Ref, Result, implement};

use super::ShellState;
use crate::qpc_now_ns;

fn drop_kinds() -> DataKinds { DataKinds::FILES | DataKinds::PNG | DataKinds::TEXT }

fn files(data: &IDataObject) -> Option<Vec<FileHandle>> { crate::clipboard::payload(data, DataKinds::FILES, None).map(|payload| payload.files) }

#[implement(IDropTarget)]
pub(super) struct DropTarget {
    hwnd: HWND,
    drag: RefCell<DragSession>,
    files: RefCell<Option<Vec<FileHandle>>>,
    point: Cell<POINT>,
}

impl DropTarget {
    pub(super) fn new(hwnd: HWND) -> Self {
        Self { hwnd, drag: RefCell::default(), files: RefCell::default(), point: Cell::new(POINT::default()) }
    }

    fn route(&self, phase: DropPhase, files: Option<Vec<FileHandle>>, effect: *mut DROPEFFECT) {
        let drag = self.drag.borrow().clone();
        if !effect.is_null() {
            unsafe { *effect = if drag.accepts() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        }
        let state = unsafe { (GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const RefCell<ShellState>).as_ref() };
        let Some(Ok(mut state)) = state.map(RefCell::try_borrow_mut) else { return };
        let position_logical = state.client_point_logical(state.screen_to_client_phys(self.point.get()));
        state.route_input(RouterInput::Drop(drag.input(phase, position_logical, files, qpc_now_ns())));
    }

    fn track(&self, point: &POINTL) { self.point.set(POINT { x: point.x, y: point.y }); }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.track(point);
        let kinds = data.as_ref().map_or(DataKinds::empty(), |data| crate::clipboard::kinds(data, None).intersection(drop_kinds()));
        *self.drag.borrow_mut() = DragSession::new(kinds);
        *self.files.borrow_mut() = data.as_ref().filter(|_| kinds.contains(DataKinds::FILES)).and_then(files);
        self.route(DropPhase::Enter, self.files.borrow().clone(), effect);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.track(point);
        self.route(DropPhase::Move, self.files.borrow().clone(), effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.route(DropPhase::Leave, None, std::ptr::null_mut());
        self.drag.take();
        self.files.take();
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.track(point);
        self.route(DropPhase::Drop, data.as_ref().and_then(files), effect);
        self.drag.take();
        self.files.take();
        Ok(())
    }
}
