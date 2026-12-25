use super::plist::{KeyedArchive, Value as Archived};
use super::sqlite::{Table, Value as Cell};
use crate::base64;
use psd_format::descriptor::{Descriptor, Id, Value as Described};
use serde_json::{Map, Value as Json, json};

pub(super) type Values = Map<String, Json>;

const ARCHIVE_DEPTH: usize = 32;
const ARCHIVE_ROOM: usize = 4 << 20;

fn data(bytes: &[u8]) -> Json { json!({ "base64": base64::encode(bytes) }) }

pub(super) fn of_row(table: &Table, row: &[Cell]) -> Values {
    table.columns.iter().zip(row).filter_map(|(column, cell)| Some((column.clone(), match cell {
        Cell::Null => return None,
        Cell::Int(whole) => json!(whole),
        Cell::Real(real) => json!(real),
        Cell::Text(text) => json!(text),
        Cell::Blob(bytes) => data(bytes),
    }))).collect()
}

pub(super) fn of_archive(archive: &KeyedArchive) -> Option<Values> {
    match archived(archive, archive.root()?.fields(), ARCHIVE_DEPTH, &mut { ARCHIVE_ROOM })? {
        Json::Object(values) => Some(values),
        _ => None,
    }
}

fn archived(archive: &KeyedArchive, value: &Archived, depth: usize, room: &mut usize) -> Option<Json> {
    let Some(value) = archive.follow(value) else { return Some(Json::Null) };
    let length = match value {
        Archived::String(text) => text.len(),
        Archived::Data(bytes) => bytes.len(),
        Archived::Dict(fields) => fields.keys().map(String::len).sum(),
        _ => 0,
    };
    *room = room.checked_sub(length + size_of::<u64>())?;
    let depth = depth.checked_sub(1)?;
    let mut inside = |value: &Archived| archived(archive, value, depth, room);
    Some(match value {
        Archived::Null | Archived::Uid(_) => Json::Null,
        Archived::Bool(on) => json!(on),
        Archived::Int(whole) => json!(whole),
        Archived::Real(real) | Archived::Date(real) => json!(real),
        Archived::Data(bytes) => data(bytes),
        Archived::String(text) if text == "$null" => Json::Null,
        Archived::String(text) => json!(text),
        Archived::Array(items) => items.iter().map(inside).collect::<Option<_>>()?,
        Archived::Dict(fields) => match ["NS.keys", "NS.objects", "NS.string", "NS.data"].map(|key| fields.get(key)) {
            [Some(Archived::Array(keys)), Some(Archived::Array(items)), ..] => keys.iter().zip(items).map(|(key, item)| {
                let key = inside(key)?;
                Some((key.as_str().map_or_else(|| key.to_string(), str::to_owned), inside(item)?))
            }).collect::<Option<_>>()?,
            [_, Some(content), ..] | [_, _, Some(content), _] | [.., Some(content)] => inside(content)?,
            _ => fields.iter().filter(|(key, _)| *key != "$class").map(|(key, value)| Some((key.clone(), inside(value)?))).collect::<Option<_>>()?,
        },
    })
}

pub(super) fn of_descriptor(descriptor: &Descriptor) -> Json {
    let mut values = Values::from_iter([("_class".to_owned(), json!(name(&descriptor.class_id)))]);
    for (key, value) in &descriptor.items { values.entry(name(key)).or_insert_with(|| described(value)); }
    Json::Object(values)
}

fn name(id: &Id) -> String { String::from_utf8_lossy(id.as_bytes()).into_owned() }

fn described(value: &Described) -> Json {
    match value {
        Described::Descriptor(inner) | Described::GlobalObject(inner) => of_descriptor(inner),
        Described::ObjectArray(array) => of_descriptor(&array.body),
        Described::List(items) => items.iter().map(described).collect(),
        Described::Double(real) => json!(real),
        Described::Integer(whole) => json!(whole),
        Described::LargeInteger(whole) => json!(whole),
        Described::Boolean(on) => json!(on),
        Described::UnitFloat { unit, value } => json!({ "unit": String::from_utf8_lossy(unit), "value": value }),
        Described::UnitFloats { unit, values } => json!({ "unit": String::from_utf8_lossy(unit), "values": values }),
        Described::Text(text) => json!(text.to_string_lossy()),
        Described::Enumerated { type_id, value } => json!({ "type": name(type_id), "value": name(value) }),
        Described::Class(class) | Described::GlobalClass(class) => json!({ "_class": name(&class.class_id) }),
        Described::Alias(bytes) | Described::Path(bytes) | Described::RawData(bytes) => data(bytes),
        Described::Reference(items) => json!(format!("{items:?}")),
    }
}
