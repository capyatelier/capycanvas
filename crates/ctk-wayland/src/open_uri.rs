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

pub(crate) fn open_directory(parent: &str, path: &Path) -> Result<(), String> {
    let file = File::open(path)
        .or_else(|_| path.parent().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound)).and_then(File::open))
        .map_err(|error| error.to_string())?;
    future::block_on(async {
        let connection = Connection::session().await?;
        let launcher = Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.OpenURI").await?;
        let _: OwnedObjectPath = launcher.call("OpenDirectory", &(parent, Fd::from(&file), HashMap::<&str, Value<'_>>::new())).await?;
        Ok::<(), zbus::Error>(())
    }).map_err(|error| error.to_string())
}
