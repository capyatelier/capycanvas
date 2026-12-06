const GIB: u64 = 1 << 30;
const WASM32_CEILING: u64 = i32::MAX as u64;

pub fn browser_facts(device_memory_gib: Option<f64>, wasm_bytes: Option<u64>) -> layer_core::MemoryFacts {
    let capacity = device_memory_gib.filter(|gib| gib.is_finite() && *gib > 0.).map(|gib| (gib * GIB as f64).min(u64::MAX as f64) as u64);
    let headroom = WASM32_CEILING.saturating_sub(wasm_bytes.unwrap_or(0));
    layer_core::MemoryFacts {
        host_default_bytes: Some(capacity.map_or(2 * GIB, |bytes| bytes / 4).min(headroom)),
        process_limit_bytes: Some(WASM32_CEILING),
        process_used_bytes: wasm_bytes,
        ..Default::default()
    }
}

#[cfg(target_arch = "wasm32")]
pub fn seed_process_budget() {
    use wasm_bindgen::JsCast;
    static SEEDED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    SEEDED.get_or_init(|| {
        let device_memory = js_sys::Reflect::get(&js_sys::global(), &"navigator".into()).ok()
            .and_then(|navigator| js_sys::Reflect::get(&navigator, &"deviceMemory".into()).ok())
            .and_then(|value| value.as_f64());
        let used = wasm_bindgen::memory().dyn_into::<js_sys::WebAssembly::Memory>().ok()
            .map(|memory| js_sys::Uint8Array::new(&memory.buffer()).length() as u64);
        layer_core::MemoryBudget::process().update_ram(browser_facts(device_memory, used), layer_core::MemoryBudget::now_ms());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wf2_a_browser_canvas_budget_follows_the_device_memory_instead_of_the_unknown_host_fallback() {
        let unknown = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts::default()).ram_limit_bytes();
        let tablet = layer_core::MemoryBudget::with_facts(browser_facts(Some(8.), Some(64 << 20)));
        assert_eq!(unknown, 384 << 20, "a host that reports nothing gets the small fallback");
        assert_eq!(tablet.ram_limit_bytes(), 2 * GIB - 1 - (64 << 20), "an 8 GiB browser gets a quarter of its memory, within the wasm32 address space");
        assert_eq!(browser_facts(None, None).host_default_bytes, Some(2 * GIB - 1), "a browser without deviceMemory keeps the wasm32 ceiling");
        assert_eq!(browser_facts(Some(2.), Some(0)).host_default_bytes, Some(GIB / 2));
    }
}
