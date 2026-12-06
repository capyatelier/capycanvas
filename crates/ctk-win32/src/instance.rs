use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA,
};
use windows::core::PCWSTR;

use crate::protocol::{HandOff, SingleInstance, encode_open_paths_payload, hand_off};
use crate::shell::to_wide_null;

pub struct InstanceClaim(HANDLE);

impl Drop for InstanceClaim {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn claim_or_forward(instance: &SingleInstance, paths: &[PathBuf]) -> Result<Option<InstanceClaim>, String> {
    let name = to_wide_null(&format!("Local\\{}", instance.window_class));
    let owner = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.map_err(|err| format!("instance lock: {err}"))?;
    let forwarded: Vec<String> = paths
        .iter()
        .map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone()).to_string_lossy().into_owned())
        .collect();
    let payload = encode_open_paths_payload(&forwarded);
    let started = Instant::now();
    let outcome = hand_off(
        || started.elapsed().as_millis() as u64,
        |wait| matches!(unsafe { WaitForSingleObject(owner, wait) }, WAIT_OBJECT_0 | WAIT_ABANDONED),
        || forward_launch(instance, &payload),
    );
    if outcome == HandOff::Primary {
        return Ok(Some(InstanceClaim(owner)));
    }
    let _ = unsafe { CloseHandle(owner) };
    match outcome {
        HandOff::Unanswered => Err("the running instance did not accept the launch".into()),
        _ => Ok(None),
    }
}

fn forward_launch(instance: &SingleInstance, payload: &[u8]) -> bool {
    let class_name = to_wide_null(&instance.window_class);
    let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()) }) else { return false };
    if hwnd.0.is_null() {
        return false;
    }
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    let _ = unsafe { AllowSetForegroundWindow(process) };
    let data = COPYDATASTRUCT {
        dwData: instance.open_paths_tag,
        cbData: payload.len() as u32,
        lpData: if payload.is_empty() { std::ptr::null_mut() } else { payload.as_ptr() as *mut c_void },
    };
    let mut accepted = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const COPYDATASTRUCT as isize), SMTO_ABORTIFHUNG, 10_000,
            Some(&mut accepted))
    };
    sent.0 != 0 && accepted == 1
}
