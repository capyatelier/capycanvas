use futures_lite::{StreamExt, future};
use std::{collections::HashMap, os::unix::ffi::OsStringExt, path::PathBuf};
use zbus::{Connection, MatchRule, MessageStream, Proxy, message::Type, zvariant::{OwnedObjectPath, OwnedValue, Value}};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";

pub(super) fn choose(parent: &str, title: &str, suggested_name: &str) -> Result<Option<PathBuf>, String> {
    future::block_on(async {
        let connection = Connection::session().await?;
        request(&connection, parent, title, suggested_name).await
    }).map_err(|error| error.to_string())
}

async fn request(connection: &Connection, parent: &str, title: &str, suggested_name: &str) -> zbus::Result<Option<PathBuf>> {
    let chooser = Proxy::new(connection, DESKTOP, PATH, "org.freedesktop.portal.FileChooser").await?;
    let mut owners = chooser.receive_owner_changed().await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(DESKTOP)?
        .interface("org.freedesktop.portal.Request")?.member("Response")?.build();
    let mut responses = MessageStream::for_match_rule(rule, connection, Some(8)).await?;
    let options = HashMap::from([("current_name", Value::from(suggested_name)), ("modal", Value::from(true))]);
    let handle: OwnedObjectPath = chooser.call("SaveFile", &(parent, title, options)).await?;
    let message = future::race(async {
        while let Some(response) = responses.next().await {
            let response = response?;
            if response.header().path().is_some_and(|path| path.as_str() == handle.as_str()) { return Ok(response); }
        }
        Err(zbus::Error::Failure("File chooser disconnected".into()))
    }, async {
        while let Some(Some(_)) = owners.next().await {}
        Err(zbus::Error::Failure("File chooser disconnected".into()))
    }).await?;
    let (code, mut results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize()?;
    match code {
        0 => {
            let uris: Vec<String> = results.remove("uris").ok_or_else(|| zbus::Error::Failure("File chooser returned no destination".into()))?.try_into()?;
            let [uri] = uris.as_slice() else { return Err(zbus::Error::Failure("Expected one file destination".into())); };
            file_path(uri).map(Some).map_err(zbus::Error::Failure)
        }
        1 => Ok(None),
        _ => Err(zbus::Error::Failure("File chooser could not save the recording".into())),
    }
}

fn file_path(uri: &str) -> Result<PathBuf, String> {
    let path = uri.strip_prefix("file://").map(|rest| rest.strip_prefix("localhost").unwrap_or(rest))
        .filter(|path| path.starts_with('/') && !path.contains(['?', '#']))
        .ok_or_else(|| format!("Expected a local file destination: {uri}"))?;
    let bytes: Vec<_> = percent_encoding::percent_decode_str(path).collect();
    if bytes.contains(&0) { return Err("Invalid file destination".into()); }
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    struct FileChooser(std::sync::atomic::AtomicU32);

    #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
    impl FileChooser {
        async fn save_file(&self, parent_window: &str, title: &str, options: HashMap<String, OwnedValue>,
            #[zbus(connection)] connection: &Connection) -> zbus::fdo::Result<OwnedObjectPath> {
            assert_eq!(parent_window, "wayland:exported-owner");
            assert_eq!(title, "Save stroke recording");
            assert_eq!(<&str>::try_from(&options["current_name"]).unwrap(), "stroke-recording.capystrokes");
            let code = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let handle = "/org/freedesktop/portal/desktop/request/test/choice";
            for (path, response) in [("/org/freedesktop/portal/desktop/request/unrelated", 2), (handle, code)] {
                let result = HashMap::from([("uris", Value::from(vec!["file:///tmp/test%20name.capystrokes"]))]);
                connection.emit_signal(None::<&str>, path, "org.freedesktop.portal.Request", "Response", &(response, result)).await?;
            }
            Ok(OwnedObjectPath::try_from(handle).unwrap())
        }
    }

    #[test]
    fn portal_save_dialog_uses_its_own_request_and_preserves_early_responses() {
        const PRIVATE_BUS: &str = "CAPY_TEST_RECORDING_PORTAL";
        if std::env::var_os(PRIVATE_BUS).is_none() {
            let result = std::process::Command::new("dbus-run-session").arg("--").arg(std::env::current_exe().unwrap())
                .args(["--exact", "save_file::tests::portal_save_dialog_uses_its_own_request_and_preserves_early_responses"])
                .env(PRIVATE_BUS, "1").output().unwrap();
            assert!(result.status.success(), "{} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let _service = future::block_on(zbus::connection::Builder::session().unwrap().name(DESKTOP).unwrap()
            .serve_at(PATH, FileChooser(Default::default())).unwrap().build()).unwrap();
        let choose = || choose("wayland:exported-owner", "Save stroke recording", "stroke-recording.capystrokes");
        assert_eq!(choose().unwrap(), Some(PathBuf::from("/tmp/test name.capystrokes")));
        assert_eq!(choose().unwrap(), None);
        assert!(choose().is_err());
    }

    #[test]
    fn portal_destinations_preserve_native_paths_and_reject_nonlocal_files() {
        assert_eq!(file_path("file://localhost/tmp/Pen%20%ff%23.capystrokes").unwrap().as_os_str().as_bytes(), b"/tmp/Pen \xff#.capystrokes");
        for uri in ["file://remote/tmp/f", "https://example.org/f", "file:relative", "file:///tmp/%00", "file:///tmp/f#fragment"] {
            assert!(file_path(uri).is_err(), "{uri}");
        }
    }
}
