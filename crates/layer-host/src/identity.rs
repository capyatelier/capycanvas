//! The name each installation's saved data lives under. A release build reads
//! the shipped app's folders; every other build keeps its own.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageIdentity { pub release: &'static str, pub development: &'static str, pub bench: &'static str }

impl StorageIdentity {
    pub const WINDOWS: Self = Self { release: "CapyCanvas", development: "CapyCanvas-Gpu-Dev", bench: "CapyCanvas-Bench" };
    pub const WINDOWS_BETA: &'static str = "CapyCanvas-Beta";
    pub const APPLE: Self = Self { release: "art.capycanvas.CapyCanvas", development: "art.capycanvas.ctkbringup", bench: "art.capycanvas.bench" };
    pub const ANDROID: Self = Self { release: "art.capycanvas", development: "art.capycanvas.gpu", bench: "art.capycanvas.bench" };

    pub const fn chosen(self, release: bool, bench: bool) -> &'static str {
        assert!(!(release && bench), "a bench build cannot use the release identity");
        if release { self.release } else if bench { self.bench } else { self.development }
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
            assert!(shipped(path).contains(&format!("StorageIdentity::{identity}.chosen(cfg!(feature = \"release-identity\"), cfg!(feature = \"bench\"))")), "{path}");
        }
        let gradle = shipped("apps/layer-android/gpu/build.gradle.kts");
        for id in [StorageIdentity::ANDROID.release, StorageIdentity::ANDROID.development] { assert!(gradle.contains(&format!("\"{id}\"")), "{id}"); }
        assert!(gradle.contains("\"--features\", \"release-identity\""));
        for identity in [StorageIdentity::WINDOWS, StorageIdentity::APPLE, StorageIdentity::ANDROID] {
            assert_ne!(identity.release, identity.development);
            assert_ne!(identity.bench, identity.release);
            assert_ne!(identity.bench, identity.development);
            assert_eq!(identity.chosen(true, false), identity.release);
            assert_eq!(identity.chosen(false, false), identity.development);
            assert_eq!(identity.chosen(false, true), identity.bench);
        }
    }

    #[test]
    fn bench_builds_install_beside_the_release_and_development_apps() {
        assert_eq!(StorageIdentity::WINDOWS.bench, "CapyCanvas-Bench");
        assert_eq!(StorageIdentity::APPLE.bench, "art.capycanvas.bench");
        assert_eq!(StorageIdentity::ANDROID.bench, "art.capycanvas.bench");
        let gradle = shipped("apps/layer-android/gpu/build.gradle.kts");
        assert!(gradle.contains(&format!("\"{}\"", StorageIdentity::ANDROID.bench)));
        assert!(gradle.contains("\"--features\", \"bench\""));
        assert!(std::panic::catch_unwind(|| StorageIdentity::ANDROID.chosen(true, true)).is_err());
    }

    #[test]
    fn the_windows_beta_installs_beside_the_release_with_its_own_settings() {
        let windows = StorageIdentity::WINDOWS;
        assert!(![windows.release, windows.development, windows.bench].contains(&StorageIdentity::WINDOWS_BETA));
        assert!(shipped("apps/layer-windows-gpu/src/storage.rs").contains("if cfg!(feature = \"release-identity\") && layer_build_info::BETA { layer_host::StorageIdentity::WINDOWS_BETA } else"));
        let installer = shipped("apps/layer-windows-gpu/packaging/package-installer.ps1");
        assert!(installer.contains(&format!("folder='{}'", StorageIdentity::WINDOWS_BETA)));
        assert!(installer.contains(&format!("folder='{}'", windows.release)));
    }
}
