use std::cell::{Cell, RefCell};

use ctk_runtime::router::RouterInput;
use ctk_runtime::services::{DataKinds, DataPayload, DropFeedback, DropInput, DropPhase};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{GWLP_USERDATA, GetWindowLongPtrW};
use windows::core::{Ref, Result, implement};

use super::ShellState;
use crate::qpc_now_ns;

fn drop_kinds() -> DataKinds { DataKinds::FILES | DataKinds::PNG | DataKinds::TEXT }

#[implement(IDropTarget)]
pub(super) struct DropTarget {
    hwnd: HWND,
    kinds: Cell<DataKinds>,
    files: RefCell<Option<DataPayload>>,
    feedback: RefCell<DropFeedback>,
    point: Cell<POINT>,
}

impl DropTarget {
    pub(super) fn new(hwnd: HWND) -> Self {
        Self { hwnd, kinds: Cell::new(DataKinds::empty()), files: RefCell::new(None), feedback: RefCell::default(), point: Cell::new(POINT::default()) }
    }

    fn route(&self, phase: DropPhase, payload: Option<DataPayload>, effect: *mut DROPEFFECT) {
        let feedback = self.feedback.borrow().clone();
        if !effect.is_null() {
            let accepts = !self.kinds.get().is_empty() && feedback.accepts() != Some(false);
            unsafe { *effect = if accepts { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        }
        let state = unsafe { (GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const RefCell<ShellState>).as_ref() };
        let Some(Ok(mut state)) = state.map(RefCell::try_borrow_mut) else { return };
        let position_logical = state.client_point_logical(state.screen_to_client_phys(self.point.get()));
        state.route_input(RouterInput::Drop(DropInput {
            phase, surface: None, position_logical, kinds: self.kinds.get(), payload, feedback, time_ns: qpc_now_ns(),
        }));
    }

    fn track(&self, point: &POINTL) { self.point.set(POINT { x: point.x, y: point.y }); }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.track(point);
        *self.feedback.borrow_mut() = DropFeedback::default();
        self.kinds.set(data.as_ref().map_or(DataKinds::empty(), |data| crate::clipboard::kinds(data, None).intersection(drop_kinds())));
        *self.files.borrow_mut() = data.as_ref().filter(|_| self.kinds.get().contains(DataKinds::FILES))
            .and_then(|data| crate::clipboard::payload(data, DataKinds::FILES, None));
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
        self.kinds.set(DataKinds::empty());
        self.files.borrow_mut().take();
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.track(point);
        let payload = data.as_ref().and_then(|data| crate::clipboard::payload(data, drop_kinds(), None));
        self.route(DropPhase::Drop, payload, effect);
        self.kinds.set(DataKinds::empty());
        self.files.borrow_mut().take();
        Ok(())
    }
}
