use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileHandle, PersistedFolder, default_persisted_folder, folder_label_for_path};
use futures_lite::{StreamExt, future};
use std::{collections::HashMap, os::unix::ffi::{OsStrExt, OsStringExt}, path::{Path, PathBuf}};
use zbus::{Connection, MatchRule, MessageStream, Proxy, message::Type, zvariant::{OwnedObjectPath, OwnedValue, Value}};

pub(crate) const DESKTOP: &str = "org.freedesktop.portal.Desktop";
pub(crate) const PATH: &str = "/org/freedesktop/portal/desktop";
const DOCUMENTS_BUS: &str = "org.freedesktop.portal.Documents";
const DOCUMENTS_PATH: &str = "/org/freedesktop/portal/documents";

pub(crate) fn choose(parent: &str, request: &FileChooserRequest) -> Result<FileChoice, String> {
    future::block_on(async {
        let connection = Connection::session().await?;
        portal_request(&connection, parent, request).await
    }).map_err(|error| error.to_string())
}

fn glob(extension: &str) -> String {
    extension.chars().fold("*.".to_owned(), |mut glob, c| {
        if c.is_ascii_alphabetic() { glob.extend(['[', c.to_ascii_lowercase(), c.to_ascii_uppercase(), ']']); } else { glob.push(c); }
        glob
    })
}

fn options(request: &FileChooserRequest) -> HashMap<&'static str, Value<'_>> {
    let filters: Vec<(String, Vec<(u32, String)>)> = request.filters.iter()
        .map(|filter| (filter.name.to_string(), filter.extensions.iter().map(|extension| (0, glob(extension))).collect()))
        .collect();
    let current = filters.first().cloned();
    let mut options = HashMap::from([
        ("modal", Value::from(true)),
        ("accept_label", Value::from(&*request.accept_label)),
    ]);
    if !filters.is_empty() {
        options.insert("filters", Value::from(filters));
    }
    if let Some(current) = current {
        options.insert("current_filter", Value::from(current));
    }
    if let Some(folder) = request.folder.as_ref().and_then(|folder| folder.local_path()) {
        options.insert("current_folder", Value::from(folder.as_os_str().as_bytes().iter().copied().chain([0]).collect::<Vec<u8>>()));
    }
    match &request.mode {
        FileChooserMode::Open { multiple } => options.insert("multiple", Value::from(*multiple)),
        FileChooserMode::OpenFolder => options.insert("directory", Value::from(true)),
        FileChooserMode::Save { name } => options.insert("current_name", Value::from(name.as_str())),
    };
    options
}

async fn portal_request(connection: &Connection, parent: &str, request: &FileChooserRequest) -> zbus::Result<FileChoice> {
    let chooser = Proxy::new(connection, DESKTOP, PATH, "org.freedesktop.portal.FileChooser").await?;
    let mut owners = chooser.receive_owner_changed().await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(DESKTOP)?
        .interface("org.freedesktop.portal.Request")?.member("Response")?.build();
    let mut responses = MessageStream::for_match_rule(rule, connection, Some(8)).await?;
    let method = match request.mode {
        FileChooserMode::Open { .. } | FileChooserMode::OpenFolder => "OpenFile",
        FileChooserMode::Save { .. } => "SaveFile",
    };
    let handle: OwnedObjectPath = chooser.call(method, &(parent, &*request.title, options(request))).await?;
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
            let uris: Vec<String> = results.remove("uris").map(TryInto::try_into).transpose()?.unwrap_or_default();
            let files = uris.iter().map(|uri| file_path(uri).map(FileHandle::local)).collect::<Result<Vec<_>, _>>().map_err(zbus::Error::Failure)?;
            Ok(if files.is_empty() { FileChoice::Cancelled } else { FileChoice::Selected(files) })
        }
        _ => Ok(FileChoice::Cancelled),
    }
}

pub(crate) fn file_path(uri: &str) -> Result<PathBuf, String> {
    let path = uri.strip_prefix("file://").map(|rest| rest.strip_prefix("localhost").unwrap_or(rest))
        .filter(|path| path.starts_with('/') && !path.contains(['?', '#']))
        .ok_or_else(|| format!("Expected a local file destination: {uri}"))?;
    let bytes: Vec<_> = percent_encoding::percent_decode_str(path).collect();
    if bytes.contains(&0) { return Err("Invalid file destination".into()); }
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

pub(crate) fn portal_doc_id(path: &Path) -> Option<(&str, PathBuf)> {
    let mut components = path.components();
    if components.next()?.as_os_str() != "/"
        || components.next()?.as_os_str() != "run"
        || components.next()?.as_os_str() != "user"
    {
        return None;
    }
    let uid = components.next()?.as_os_str().to_str()?;
    if uid.is_empty() || !uid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if components.next()?.as_os_str() != "doc" {
        return None;
    }
    let doc_id = components.next()?.as_os_str().to_str()?;
    if doc_id.is_empty() {
        return None;
    }
    let mut rest = PathBuf::new();
    for part in components {
        rest.push(part.as_os_str());
    }
    Some((doc_id, rest))
}

async fn portal_host_path(doc_id: &str) -> Option<PathBuf> {
    let connection = Connection::session().await.ok()?;
    let proxy = Proxy::new(&connection, DOCUMENTS_BUS, DOCUMENTS_PATH, DOCUMENTS_BUS).await.ok()?;
    let mut paths: HashMap<String, Vec<u8>> = proxy.call("GetHostPaths", &(vec![doc_id],)).await.ok()?;
    let mut host_bytes = paths.remove(doc_id)?;
    while host_bytes.last() == Some(&0) {
        host_bytes.pop();
    }
    if host_bytes.is_empty() {
        return None;
    }
    Some(std::ffi::OsString::from_vec(host_bytes).into())
}

pub(crate) fn persist_folder_with_lookup(
    file: &FileHandle,
    lookup: impl FnOnce(&str) -> Option<PathBuf>,
) -> PersistedFolder {
    let Some(path) = file.local_path() else {
        return default_persisted_folder(file);
    };
    let token = path.to_string_lossy().into_owned();
    let fallback_label = folder_label_for_path(path)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file.name().to_owned());
    if let Some((doc_id, _)) = portal_doc_id(path) {
        if let Some(host_path) = lookup(doc_id) {
            let label = folder_label_for_path(&host_path).unwrap_or(fallback_label);
            let place = host_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return PersistedFolder { label, place, token };
        }
        return PersistedFolder { label: fallback_label, place: None, token };
    }
    default_persisted_folder(file)
}

pub(crate) fn persist_folder(file: &FileHandle) -> PersistedFolder {
    persist_folder_with_lookup(file, |doc_id| future::block_on(portal_host_path(doc_id)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ctk_runtime::services::FileFilter;

    struct FileChooser(std::sync::atomic::AtomicU32);

    async fn respond(connection: &Connection, code: u32, uris: Vec<&str>) -> zbus::fdo::Result<OwnedObjectPath> {
        let handle = "/org/freedesktop/portal/desktop/request/test/choice";
        for (path, response) in [("/org/freedesktop/portal/desktop/request/unrelated", 2), (handle, code)] {
            let result = HashMap::from([("uris", Value::from(uris.clone()))]);
            connection.emit_signal(None::<&str>, path, "org.freedesktop.portal.Request", "Response", &(response, result)).await?;
        }
        Ok(OwnedObjectPath::try_from(handle).unwrap())
    }

    fn assert_shared_options(parent_window: &str, title: &str, options: &HashMap<String, OwnedValue>) {
        assert_eq!((parent_window, title), ("wayland:exported-owner", "Open"));
        assert_eq!(<&str>::try_from(&options["accept_label"]).unwrap(), "Choose");
        assert!(bool::try_from(&options["modal"]).unwrap());
        let filters: Vec<(String, Vec<(u32, String)>)> = options["filters"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(filters, [("Drawings".to_owned(), vec![(0, glob("capy")), (0, glob("png"))])]);
        let current: (String, Vec<(u32, String)>) = options["current_filter"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(current, filters[0], "the first filter starts selected, as GTK's default filter does");
    }

    #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
    impl FileChooser {
        async fn save_file(&self, parent_window: &str, title: &str, options: HashMap<String, OwnedValue>,
            #[zbus(connection)] connection: &Connection) -> zbus::fdo::Result<OwnedObjectPath> {
            assert_shared_options(parent_window, title, &options);
            assert_eq!(<&str>::try_from(&options["current_name"]).unwrap(), "Untitled.capy");
            assert!(!options.contains_key("current_folder"));
            let code = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            respond(connection, code, vec!["file:///tmp/test%20name.capy"]).await
        }

        async fn open_file(&self, parent_window: &str, title: &str, options: HashMap<String, OwnedValue>,
            #[zbus(connection)] connection: &Connection) -> zbus::fdo::Result<OwnedObjectPath> {
            assert_shared_options(parent_window, title, &options);
            assert!(bool::try_from(&options["multiple"]).unwrap());
            assert_eq!(Vec::<u8>::try_from(options["current_folder"].try_clone().unwrap()).unwrap(), b"/tmp/drawings\0");
            respond(connection, 0, vec!["file:///tmp/a.capy", "file:///tmp/b%20c.png"]).await
        }
    }

    pub(crate) fn run_in_private_dbus(private_env: &str, test_name: &str) -> bool {
        if std::env::var_os(private_env).is_some() {
            return false;
        }
        let result = match std::process::Command::new("dbus-run-session")
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test_name])
            .env(private_env, "1")
            .output()
        {
            Ok(output) => output,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipping {test_name}: dbus-run-session is not available");
                return true;
            }
            Err(err) => panic!("failed to start dbus-run-session for {test_name}: {err}"),
        };
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        true
    }

    #[test]
    fn portal_chooser_sends_the_request_and_preserves_early_responses() {
        const PRIVATE_BUS: &str = "CAPY_TEST_FILE_CHOOSER_PORTAL";
        if run_in_private_dbus(
            PRIVATE_BUS,
            "file_chooser::tests::portal_chooser_sends_the_request_and_preserves_early_responses",
        ) {
            return;
        }
        let _service = future::block_on(zbus::connection::Builder::session().unwrap().name(DESKTOP).unwrap()
            .serve_at(PATH, FileChooser(Default::default())).unwrap().build()).unwrap();
        let save = FileChooserRequest {
            mode: FileChooserMode::Save { name: "Untitled.capy".into() },
            title: "Open".into(),
            accept_label: "Choose".into(),
            filters: vec![FileFilter { name: "Drawings".into(), extensions: vec!["capy", "png"] }],
            folder: None,
            staged: None,
        };
        let choose = |request| choose("wayland:exported-owner", request);
        assert_eq!(choose(&save).unwrap(), FileChoice::Selected(vec![FileHandle::local("/tmp/test name.capy")]));
        assert_eq!(choose(&save).unwrap(), FileChoice::Cancelled);
        assert_eq!(choose(&save).unwrap(), FileChoice::Cancelled, "a portal interaction ended another way is dismissed, as in GTK");
        let open = FileChooserRequest { mode: FileChooserMode::Open { multiple: true }, folder: Some(FileHandle::local("/tmp/drawings")), ..save.clone() };
        assert_eq!(choose(&open).unwrap(), FileChoice::Selected(vec![FileHandle::local("/tmp/a.capy"), FileHandle::local("/tmp/b c.png")]));
    }

    #[test]
    fn portal_destinations_preserve_native_paths_and_reject_nonlocal_files() {
        assert_eq!(glob("JPEG2"), "*.[jJ][pP][eE][gG]2");
        assert_eq!(file_path("file://localhost/tmp/Pen%20%ff%23.capystrokes").unwrap().as_os_str().as_bytes(), b"/tmp/Pen \xff#.capystrokes");
        for uri in ["file://remote/tmp/f", "https://example.org/f", "file:relative", "file:///tmp/%00", "file:///tmp/f#fragment"] {
            assert!(file_path(uri).is_err(), "{uri}");
        }
    }

    #[test]
    fn portal_doc_id_and_persist_folder_use_host_path_or_fallback_to_folder_name() {
        let portal = Path::new("/run/user/1000/doc/abc12345/Comics");
        assert_eq!(portal_doc_id(portal), Some(("abc12345", PathBuf::from("Comics"))));
        assert_eq!(portal_doc_id(Path::new("/home/alice/Projects/Comics")), None);

        let handle = FileHandle::local(portal);
        let resolved = persist_folder_with_lookup(&handle, |id| {
            assert_eq!(id, "abc12345");
            Some(PathBuf::from("/home/alice/Projects/Comics"))
        });
        assert_eq!(resolved.label, "Comics");
        assert_eq!(resolved.place.as_deref(), Some("Projects"));
        assert_eq!(resolved.token, "/run/user/1000/doc/abc12345/Comics");

        let fallback = persist_folder_with_lookup(&handle, |_| None);
        assert_eq!(fallback.label, "Comics");
        assert_eq!(fallback.place, None);
        assert_eq!(fallback.token, "/run/user/1000/doc/abc12345/Comics");

        let plain = persist_folder_with_lookup(&FileHandle::local("/home/alice/Projects/Comics"), |_| unreachable!());
        assert_eq!(plain.label, "Comics");
        assert_eq!(plain.place.as_deref(), Some("Projects"));
    }

    struct DocumentsPortal;

    #[zbus::interface(name = "org.freedesktop.portal.Documents")]
    impl DocumentsPortal {
        async fn get_host_paths(&self, doc_ids: Vec<String>) -> zbus::fdo::Result<HashMap<String, Vec<u8>>> {
            let mut out = HashMap::new();
            for id in doc_ids {
                if id == "abc12345" {
                    out.insert(id, b"/home/alice/Projects/Comics\0".to_vec());
                }
            }
            Ok(out)
        }
    }

    #[test]
    fn portal_persist_folder_queries_get_host_paths_without_requiring_info() {
        const PRIVATE_BUS: &str = "CAPY_TEST_DOCUMENTS_PORTAL";
        if run_in_private_dbus(
            PRIVATE_BUS,
            "file_chooser::tests::portal_persist_folder_queries_get_host_paths_without_requiring_info",
        ) {
            return;
        }
        let _service = future::block_on(zbus::connection::Builder::session().unwrap().name(DOCUMENTS_BUS).unwrap()
            .serve_at(DOCUMENTS_PATH, DocumentsPortal).unwrap().build()).unwrap();

        let resolved = persist_folder(&FileHandle::local("/run/user/1000/doc/abc12345/Comics"));
        assert_eq!(resolved.label, "Comics");
        assert_eq!(resolved.place.as_deref(), Some("Projects"));
        assert_eq!(resolved.token, "/run/user/1000/doc/abc12345/Comics");

        let fallback = persist_folder(&FileHandle::local("/run/user/1000/doc/missing99/Comics"));
        assert_eq!(fallback.label, "Comics");
        assert_eq!(fallback.place, None);
        assert_eq!(fallback.token, "/run/user/1000/doc/missing99/Comics");
    }
}
