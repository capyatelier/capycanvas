pub const VERSION: &str = env!("CAPY_BUILD_VERSION");
pub const BETA: bool = !env!("CAPY_BUILD_BETA_VERSION").is_empty();

#[inline(never)]
pub fn revision() -> &'static str {
    env!("CAPY_BUILD_REVISION")
}

#[inline(never)]
pub fn beta_version() -> &'static str {
    env!("CAPY_BUILD_BETA_VERSION")
}

pub fn display_version(package_version: &str, beta: &str, revision: &str, unoptimized: bool) -> String {
    if !beta.is_empty() { return beta.into(); }
    if revision.is_empty() { return package_version.into(); }
    format!("{package_version}-dev+{revision}{}", if unoptimized { "\u{a0}dbg" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_version_prioritizes_beta_then_public_then_dev_revision() {
        assert_eq!(display_version("1.2.0", "1.2.0-beta.37", "12ae790db", true), "1.2.0-beta.37");
        assert_eq!(display_version("1.2.0", "", "", true), "1.2.0");
        assert_eq!(display_version("1.2.0", "", "12ae790db", false), "1.2.0-dev+12ae790db");
        assert_eq!(display_version("1.2.0", "", "12ae790db*", true), "1.2.0-dev+12ae790db*\u{a0}dbg");
    }

    #[test]
    fn build_version_tracks_beta_or_package_version() {
        let expected = if beta_version().is_empty() { env!("CARGO_PKG_VERSION") } else { beta_version() };
        assert_eq!(VERSION, expected);
    }
}
