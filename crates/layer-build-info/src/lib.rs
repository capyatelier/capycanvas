#[inline(never)]
pub fn revision() -> &'static str {
    env!("CAPY_BUILD_REVISION")
}
