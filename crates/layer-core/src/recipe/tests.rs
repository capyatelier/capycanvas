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

fn engines(mask: table::Engines) -> impl Iterator<Item = Engine> { Engine::ALL.iter().copied().filter(move |engine| mask & engine.bit() != 0) }

fn later_versions(setting: &table::Setting) -> std::collections::BTreeMap<u8, table::Engines> {
    let mut found = std::collections::BTreeMap::new();
    for engine in engines(setting.engines) {
        let version = table::version_of(engine, setting.id);
        if version > 1 { *found.entry(version).or_default() |= engine.bit(); }
    }
    found
}

fn keep_up_to_date(name: &str, text: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(name);
    if std::env::var_os("CAPY_BLESS").as_deref() == Some(std::ffi::OsStr::new("1")) { std::fs::write(&path, text).unwrap(); }
    assert!(std::fs::read_to_string(&path).is_ok_and(|kept| kept == text), "{name} differs from the table; CAPY_BLESS=1 writes it again");
}
