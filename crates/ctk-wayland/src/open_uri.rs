use crate::file_chooser::{DESKTOP, PATH};
use futures_lite::future;
use std::collections::HashMap;
use zbus::{Connection, Proxy, zvariant::{OwnedObjectPath, Value}};

pub(crate) fn open(parent: &str, uri: &str) -> Result<(), String> {
    future::block_on(async {
        let connection = Connection::session().await?;
        let launcher = Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.OpenURI").await?;
        let _: OwnedObjectPath = launcher.call("OpenURI", &(parent, uri, HashMap::<&str, Value<'_>>::new())).await?;
        Ok::<(), zbus::Error>(())
    }).map_err(|error| error.to_string())
}
