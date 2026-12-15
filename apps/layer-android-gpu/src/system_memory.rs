use jni::{JNIEnv, JavaVM, objects::{GlobalRef, JClass, JLongArray}};
use layer_core::memory_budget::AndroidMemory;
use std::sync::OnceLock;

static SYSTEM: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

pub(crate) fn install(env: &mut JNIEnv) -> Result<(), String> {
    if SYSTEM.get().is_some() {
        return Ok(());
    }
    let class = env.find_class("art/capycanvas/gpu/SystemMemory").and_then(|class| env.new_global_ref(class)).map_err(|error| error.to_string())?;
    let vm = env.get_java_vm().map_err(|error| error.to_string())?;
    if SYSTEM.set((vm, class)).is_ok() {
        layer_core::memory_budget::read_android_memory_with(read);
    }
    Ok(())
}

fn read() -> Option<AndroidMemory> {
    let (vm, class) = SYSTEM.get()?;
    let mut env = vm.attach_current_thread_permanently().ok()?;
    let sample = env
        .with_local_frame(4, |env| -> jni::errors::Result<Option<[i64; 4]>> {
            let class: &JClass = class.as_obj().into();
            let array = env.call_static_method(class, "sample", "()[J", &[])?.l()?;
            if array.is_null() {
                return Ok(None);
            }
            let mut values = [0; 4];
            env.get_long_array_region(JLongArray::from(array), 0, &mut values)?;
            Ok(Some(values))
        })
        .unwrap_or_else(|_| {
            let _ = env.exception_clear();
            None
        })?;
    let [total, available, threshold, low_memory] = sample;
    Some(AndroidMemory {
        total_bytes: u64::try_from(total).ok()?,
        available_bytes: u64::try_from(available).ok()?,
        threshold_bytes: u64::try_from(threshold).ok()?,
        low_memory: low_memory != 0,
    })
}
