use jni::{JNIEnv, JavaVM, objects::{GlobalRef, JClass, JIntArray, JString}};
use layer_ui::{Battery, BatteryCharge, BatteryReading};
use std::sync::OnceLock;

static STATUS: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

const STATUS_CHARGING: i32 = 2;
const STATUS_DISCHARGING: i32 = 3;
const STATUS_NOT_CHARGING: i32 = 4;
const STATUS_FULL: i32 = 5;

pub(crate) fn install(env: &mut JNIEnv) -> Result<(), String> {
    if STATUS.get().is_some() {
        return Ok(());
    }
    let class = env.find_class("art/capycanvas/gpu/SystemStatus").and_then(|class| env.new_global_ref(class)).map_err(|error| error.to_string())?;
    let vm = env.get_java_vm().map_err(|error| error.to_string())?;
    let _ = STATUS.set((vm, class));
    Ok(())
}

pub(crate) fn read() -> Option<layer_ui_owner::SystemStatus> {
    let (vm, class) = STATUS.get()?;
    let mut env = vm.attach_current_thread_permanently().ok()?;
    let (clock_text, battery) = env
        .with_local_frame(4, |env| -> jni::errors::Result<(Option<String>, Option<[i32; 4]>)> {
            let class: &JClass = class.as_obj().into();
            let clock = env.call_static_method(class, "clock", "()Ljava/lang/String;", &[])?.l()?;
            let clock = if clock.is_null() { None } else { Some(env.get_string(&JString::from(clock))?.into()) };
            let battery = env.call_static_method(class, "battery", "()[I", &[])?.l()?;
            if battery.is_null() {
                return Ok((clock, None));
            }
            let mut values = [0; 4];
            env.get_int_array_region(JIntArray::from(battery), 0, &mut values)?;
            Ok((clock, Some(values)))
        })
        .unwrap_or_else(|_| {
            let _ = env.exception_clear();
            (None, None)
        });
    Some(layer_ui_owner::SystemStatus { clock_text, battery: battery.and_then(battery_from_sticky_intent) })
}

#[cfg(feature = "bench")]
pub(crate) fn thermal() -> layer_ui_owner::bench::Thermal {
    const STATES: [&str; 7] = ["none", "light", "moderate", "severe", "critical", "emergency", "shutdown"];
    let status = STATUS.get().and_then(|(vm, class)| {
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let class: &JClass = class.as_obj().into();
        let status = env.call_static_method(class, "thermal", "()I", &[]).and_then(|value| value.i());
        if status.is_err() {
            let _ = env.exception_clear();
        }
        status.ok().and_then(|status| usize::try_from(status).ok())
    });
    match status.and_then(|status| Some((status, *STATES.get(status)?))) {
        Some((status, state)) => layer_ui_owner::bench::Thermal { state, cool: status <= 1 },
        None => layer_ui_owner::bench::Thermal::UNKNOWN,
    }
}

fn battery_from_sticky_intent([level, scale, status, low]: [i32; 4]) -> Option<Battery> {
    if level < 0 || scale <= 0 {
        return None;
    }
    Battery::from_readings(&[BatteryReading {
        fraction: f64::from(level) / f64::from(scale),
        full_wh: None,
        charge: match status {
            STATUS_CHARGING => BatteryCharge::Charging,
            STATUS_DISCHARGING => BatteryCharge::Discharging,
            STATUS_NOT_CHARGING => BatteryCharge::Idle,
            STATUS_FULL => BatteryCharge::Full,
            _ => BatteryCharge::Unknown,
        },
        low: low != 0,
    }])
}
