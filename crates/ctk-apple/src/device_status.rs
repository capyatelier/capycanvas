use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle, NSLocale, NSProcessInfo, NSProcessInfoThermalState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InternalBattery {
    pub fraction: f64,
    pub charging: bool,
    pub charged: bool,
    pub low: bool,
}

pub fn thermal_state() -> Option<&'static str> {
    objc2::rc::autoreleasepool(|_| match NSProcessInfo::processInfo().thermalState() {
        NSProcessInfoThermalState::Nominal => Some("nominal"),
        NSProcessInfoThermalState::Fair => Some("fair"),
        NSProcessInfoThermalState::Serious => Some("serious"),
        NSProcessInfoThermalState::Critical => Some("critical"),
        _ => None,
    })
}

pub fn local_time_text() -> String {
    objc2::rc::autoreleasepool(|_| {
        let formatter = NSDateFormatter::new();
        formatter.setLocale(Some(&NSLocale::autoupdatingCurrentLocale()));
        formatter.setDateStyle(NSDateFormatterStyle::NoStyle);
        formatter.setTimeStyle(NSDateFormatterStyle::ShortStyle);
        formatter.stringFromDate(&NSDate::now()).to_string()
    })
}

#[cfg(target_os = "ios")]
pub fn internal_battery() -> Option<InternalBattery> {
    use objc2_ui_kit::{UIDevice, UIDeviceBatteryState};
    dispatch2::run_on_main(|mtm| {
        let device = UIDevice::currentDevice(mtm);
        device.setBatteryMonitoringEnabled(true);
        let state = device.batteryState();
        (state != UIDeviceBatteryState::Unknown).then(|| InternalBattery {
            fraction: f64::from(device.batteryLevel()),
            charging: state == UIDeviceBatteryState::Charging,
            charged: state == UIDeviceBatteryState::Full,
            low: false,
        })
    })
}

#[cfg(target_os = "macos")]
pub fn internal_battery() -> Option<InternalBattery> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
    use std::ffi::c_void;

    const NO_LOW_BATTERY_WARNING: i32 = 1;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *mut c_void;
        fn IOPSCopyPowerSourcesList(blob: *const c_void) -> *mut c_void;
        fn IOPSGetPowerSourceDescription(blob: *const c_void, source: *const c_void) -> *const c_void;
        fn IOPSGetBatteryWarningLevel() -> i32;
    }

    objc2::rc::autoreleasepool(|_| {
        let info = unsafe { Retained::<AnyObject>::from_raw(IOPSCopyPowerSourcesInfo().cast()) }?;
        let blob: *const c_void = Retained::as_ptr(&info).cast();
        let sources = unsafe { Retained::<NSArray<AnyObject>>::from_raw(IOPSCopyPowerSourcesList(blob).cast()) }?;
        let low = unsafe { IOPSGetBatteryWarningLevel() } != NO_LOW_BATTERY_WARNING;
        sources.iter().find_map(|source| {
            let description = unsafe {
                IOPSGetPowerSourceDescription(blob, Retained::as_ptr(&source).cast())
                    .cast::<NSDictionary<NSString, AnyObject>>()
                    .as_ref()
            }?;
            let value = |key: &str| description.objectForKey(&NSString::from_str(key));
            let number = |key: &str| value(key).and_then(|value| value.downcast::<NSNumber>().ok());
            let flag = |key: &str| number(key).is_some_and(|value| value.boolValue());
            let internal = value("Type")
                .and_then(|value| value.downcast::<NSString>().ok())
                .is_some_and(|kind| kind.to_string() == "InternalBattery");
            if !internal || !flag("Is Present") {
                return None;
            }
            Some(InternalBattery {
                fraction: number("Current Capacity")?.doubleValue() / number("Max Capacity")?.doubleValue(),
                charging: flag("Is Charging"),
                charged: flag("Is Charged"),
                low,
            })
        })
    })
}
