use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, CONTROLS};
use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::zvariant::{OwnedValue, Value};

const INTERFACE: &str = "org.freedesktop.Application";
const URI_PATH: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'#').add(b'%').add(b'<').add(b'>').add(b'?').add(b'`').add(b'{').add(b'}');

pub type OpenFiles = Box<dyn Fn(Vec<PathBuf>) + Send + Sync>;

pub struct SingleInstance {
    _connection: Connection,
}

pub enum Claim {
    Primary(SingleInstance),
    Forwarded,
}

struct Application(OpenFiles);

#[zbus::interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, _platform_data: HashMap<String, OwnedValue>) {}

    fn open(&self, uris: Vec<String>, _platform_data: HashMap<String, OwnedValue>) {
        let files: Vec<_> = uris.iter().filter_map(|uri| crate::file_chooser::file_path(uri).ok()).collect();
        if !files.is_empty() { (self.0)(files); }
    }

    fn activate_action(&self, _action_name: String, _parameter: Vec<OwnedValue>, _platform_data: HashMap<String, OwnedValue>) {}
}

fn object_path(app_id: &str) -> String { format!("/{}", app_id.replace('.', "/").replace('-', "_")) }

fn file_uri(path: &Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", percent_encoding::percent_encode(path.as_os_str().as_bytes(), URI_PATH))
}

impl SingleInstance {
    pub fn claim(bus_name: &str, files: &[PathBuf], open: OpenFiles) -> Result<Claim, String> {
        let failed = |error: zbus::Error| error.to_string();
        let path = object_path(bus_name);
        let connection = Builder::session().map_err(failed)?.serve_at(path.as_str(), Application(open)).map_err(failed)?
            .build().map_err(failed)?;
        match connection.request_name_with_flags(bus_name, RequestNameFlags::DoNotQueue.into()) {
            Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => return Ok(Claim::Primary(Self { _connection: connection })),
            Ok(RequestNameReply::Exists | RequestNameReply::InQueue) | Err(zbus::Error::NameTaken) => {}
            Err(error) => return Err(error.to_string()),
        }
        let running = Proxy::new(&connection, bus_name, path.as_str(), INTERFACE).map_err(failed)?;
        let platform = HashMap::<&str, Value<'_>>::new();
        if files.is_empty() {
            running.call_method("Activate", &(platform,))
        } else {
            running.call_method("Open", &(files.iter().map(|file| file_uri(file)).collect::<Vec<_>>(), platform))
        }.map_err(failed)?;
        Ok(Claim::Forwarded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_second_launch_hands_its_files_to_the_running_instance() {
        const PRIVATE_BUS: &str = "CAPY_TEST_SINGLE_INSTANCE";
        if std::env::var_os(PRIVATE_BUS).is_none() {
            let result = std::process::Command::new("dbus-run-session").arg("--").arg(std::env::current_exe().unwrap())
                .args(["--exact", "single_instance::tests::a_second_launch_hands_its_files_to_the_running_instance"])
                .env(PRIVATE_BUS, "1").output().unwrap();
            assert!(result.status.success(), "{} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let (opened, received) = mpsc::channel();
        let name = "art.capycanvas.Test-Instance";
        let Claim::Primary(_running) = SingleInstance::claim(name, &[], Box::new(move |files| opened.send(files).unwrap())).unwrap()
            else { panic!("the first launch owns the name") };
        let files = [PathBuf::from("/tmp/a b#1.capy"), PathBuf::from("/tmp/photo.png")];
        let unused = Box::new(|_: Vec<PathBuf>| panic!("a forwarding launch never opens files itself"));
        assert!(matches!(SingleInstance::claim(name, &files, unused).unwrap(), Claim::Forwarded));
        assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), files);
        assert!(matches!(SingleInstance::claim(name, &[], Box::new(|_| {})).unwrap(), Claim::Forwarded));
        assert!(received.recv_timeout(Duration::from_millis(200)).is_err(), "a launch without files only activates");
    }
}
