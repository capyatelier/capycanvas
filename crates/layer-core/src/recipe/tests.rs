mod built_ins;
mod cases;
mod change;
mod forgive;
mod pairs;
mod pictures;
mod reference;
mod schema;
mod update;

use super::*;
use std::path::Path;

fn keep_up_to_date(name: &str, text: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(name);
    if std::env::var_os("CAPY_BLESS").as_deref() == Some(std::ffi::OsStr::new("1")) { std::fs::write(&path, text).unwrap(); }
    assert!(std::fs::read_to_string(&path).is_ok_and(|kept| kept == text), "{name} differs from the table; CAPY_BLESS=1 writes it again");
}
