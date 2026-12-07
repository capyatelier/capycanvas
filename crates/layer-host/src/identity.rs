//! The name each installation's saved data lives under. A release build reads
//! the shipped app's folders; every other build keeps its own.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageIdentity { pub release: &'static str, pub development: &'static str }

impl StorageIdentity {
    pub const WINDOWS: Self = Self { release: "CapyCanvas", development: "CapyCanvas-Gpu-Dev" };
    pub const APPLE: Self = Self { release: "art.capycanvas.CapyCanvas", development: "art.capycanvas.ctkbringup" };
    pub const ANDROID: Self = Self { release: "art.capycanvas", development: "art.capycanvas.gpu" };

    pub const fn chosen(self, release: bool) -> &'static str {
        if release { self.release } else { self.development }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(path: &str) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)).unwrap()
    }

    #[test]
    fn rec_3_release_storage_ids_name_the_shipped_apps_folders() {
        assert_eq!(StorageIdentity::WINDOWS.release, "CapyCanvas");
        assert_eq!(StorageIdentity::APPLE.release, "art.capycanvas.CapyCanvas");
        assert_eq!(StorageIdentity::ANDROID.release, "art.capycanvas");
        for (path, identity) in [("apps/layer-windows-gpu/src/storage.rs", "WINDOWS"), ("apps/layer-apple-gpu/src/lib.rs", "APPLE"), ("apps/layer-android-gpu/src/host.rs", "ANDROID")] {
            assert!(shipped(path).contains(&format!("StorageIdentity::{identity}.chosen(cfg!(feature = \"release-identity\"))")), "{path}");
        }
        let gradle = shipped("apps/layer-android/gpu/build.gradle.kts");
        for id in [StorageIdentity::ANDROID.release, StorageIdentity::ANDROID.development] { assert!(gradle.contains(&format!("\"{id}\"")), "{id}"); }
        assert!(gradle.contains("\"--features\", \"release-identity\""));
        for identity in [StorageIdentity::WINDOWS, StorageIdentity::APPLE, StorageIdentity::ANDROID] {
            assert_ne!(identity.release, identity.development);
            assert_eq!(identity.chosen(true), identity.release);
            assert_eq!(identity.chosen(false), identity.development);
        }
    }
}
