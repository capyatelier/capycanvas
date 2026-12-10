use crate::file_chooser::{DESKTOP, PATH};
use futures_lite::future;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use zbus::{Connection, Proxy, zvariant::{Fd, OwnedObjectPath, Value}};

pub(crate) fn open(parent: &str, uri: &str) -> Result<(), String> {
    future::block_on(async {
        let connection = Connection::session().await?;
        let launcher = Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.OpenURI").await?;
        let _: OwnedObjectPath = launcher.call("OpenURI", &(parent, uri, HashMap::<&str, Value<'_>>::new())).await?;
        Ok::<(), zbus::Error>(())
    }).map_err(|error| error.to_string())
}

pub(crate) fn reveal(parent: &str, path: &Path) -> Result<(), String> {
    let method = if path.is_dir() { "OpenFile" } else { "OpenDirectory" };
    let file = File::open(path)
        .or_else(|_| path.parent().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound)).and_then(File::open))
        .map_err(|error| error.to_string())?;
    future::block_on(async {
        let connection = Connection::session().await?;
        let launcher = Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.OpenURI").await?;
        let _: OwnedObjectPath = launcher.call(method, &(parent, Fd::from(&file), HashMap::<&str, Value<'_>>::new())).await?;
        Ok::<(), zbus::Error>(())
    }).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, os::fd::AsRawFd, path::PathBuf, sync::{Arc, Mutex}};
    use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue};

    type Calls = Arc<Mutex<Vec<(&'static str, PathBuf)>>>;

    struct Portal(Calls);

    impl Portal {
        fn record(&self, method: &'static str, fd: &OwnedFd) -> OwnedObjectPath {
            self.0.lock().unwrap().push((method, std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap()));
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/1/t").unwrap()
        }
    }

    #[zbus::interface(name = "org.freedesktop.portal.OpenURI")]
    impl Portal {
        async fn open_file(&self, _parent: String, fd: OwnedFd, _options: HashMap<String, OwnedValue>) -> OwnedObjectPath { self.record("OpenFile", &fd) }
        async fn open_directory(&self, _parent: String, fd: OwnedFd, _options: HashMap<String, OwnedValue>) -> OwnedObjectPath { self.record("OpenDirectory", &fd) }
    }

    #[test]
    fn show_in_files_opens_a_folder_and_shows_a_file_in_its_folder_through_the_portal() {
        if crate::file_chooser::tests::run_in_private_dbus("CAPY_TEST_SHOW_IN_FILES", "open_uri::tests::show_in_files_opens_a_folder_and_shows_a_file_in_its_folder_through_the_portal") {
            return;
        }
        let folder = std::env::temp_dir().join(format!("capy-show-in-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let drawing = folder.join("Night market #2.capy");
        std::fs::write(&drawing, b"capy").unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let _portal = futures_lite::future::block_on(zbus::connection::Builder::session().unwrap().name(super::DESKTOP).unwrap()
            .serve_at(super::PATH, Portal(Arc::clone(&calls))).unwrap().build()).unwrap();
        super::reveal("wayland:exported-owner", &folder).unwrap();
        super::reveal("wayland:exported-owner", &drawing).unwrap();
        assert_eq!(*calls.lock().unwrap(), [("OpenFile", folder.clone()), ("OpenDirectory", drawing)]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
