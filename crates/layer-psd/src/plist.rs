use std::collections::HashMap;

const MAX_DEPTH: usize = 64;
const MAX_OBJECTS: u64 = 65_536;
const MAX_NODES: usize = 65_536;
const MAX_STRING_BYTES: usize = 256 * 1024;
const MAX_DATA_BYTES: usize = 8 * 1024 * 1024;
const ARCHIVER_VERSION: i64 = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Date(f64),
    Data(Vec<u8>),
    String(String),
    Uid(u64),
    Array(Vec<Value>),
    Dict(HashMap<String, Value>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(entries) => entries.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Real(r) if r.is_finite() => Some(*r as i64),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
    }

    pub fn as_real(&self) -> Option<f64> {
        match self {
            Value::Real(r) if r.is_finite() => Some(*r),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Int(i) => Some(*i != 0),
            _ => None,
        }
    }

    pub fn as_uid(&self) -> Option<u64> {
        match self {
            Value::Uid(u) => Some(*u),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveError {
    Malformed,
    LimitExceeded,
    UnsupportedVersion,
}

pub fn read_plist(bytes: &[u8], max_bytes: usize) -> Result<Value, ArchiveError> {
    if bytes.len() < 40 || &bytes[..8] != b"bplist00" {
        return Err(ArchiveError::Malformed);
    }
    let trailer_start = bytes.len() - 32;
    let trailer = &bytes[trailer_start..];
    let offset_size = usize::from(trailer[6]);
    let ref_size = usize::from(trailer[7]);
    let count = be(&trailer[8..16]).ok_or(ArchiveError::Malformed)?;
    let top = be(&trailer[16..24]).ok_or(ArchiveError::Malformed)?;
    let table_u64 = be(&trailer[24..32]).ok_or(ArchiveError::Malformed)?;
    if !(1..=8).contains(&offset_size) || !(1..=8).contains(&ref_size) || count == 0 || top >= count {
        return Err(ArchiveError::Malformed);
    }
    if count > MAX_OBJECTS {
        return Err(ArchiveError::LimitExceeded);
    }
    let table = usize::try_from(table_u64).map_err(|_| ArchiveError::Malformed)?;
    let table_len = usize::try_from(count)
        .ok()
        .and_then(|c| c.checked_mul(offset_size))
        .ok_or(ArchiveError::Malformed)?;
    if table < 8 || table.checked_add(table_len).is_none_or(|end| end > trailer_start) {
        return Err(ArchiveError::Malformed);
    }
    let mut reader = Reader {
        bytes,
        offset_size,
        ref_size,
        count,
        table,
        nodes: 0,
        allocated: 0,
        max_bytes,
        stack: Vec::with_capacity(16),
    };
    reader.object(top, 0)
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset_size: usize,
    ref_size: usize,
    count: u64,
    table: usize,
    nodes: usize,
    allocated: usize,
    max_bytes: usize,
    stack: Vec<u64>,
}

impl Reader<'_> {
    fn charge_node(&mut self) -> Result<(), ArchiveError> {
        self.nodes = self.nodes.checked_add(1).ok_or(ArchiveError::LimitExceeded)?;
        if self.nodes > MAX_NODES {
            return Err(ArchiveError::LimitExceeded);
        }
        Ok(())
    }

    fn charge_bytes(&mut self, extra: usize) -> Result<(), ArchiveError> {
        self.allocated = self.allocated.checked_add(extra).ok_or(ArchiveError::LimitExceeded)?;
        if self.allocated > self.max_bytes {
            return Err(ArchiveError::LimitExceeded);
        }
        Ok(())
    }

    fn body_slice(&self, start: usize, len: usize) -> Result<&[u8], ArchiveError> {
        let end = start.checked_add(len).ok_or(ArchiveError::Malformed)?;
        if start < 8 || end > self.table {
            return Err(ArchiveError::Malformed);
        }
        self.bytes.get(start..end).ok_or(ArchiveError::Malformed)
    }

    fn offset_of(&self, object: u64) -> Result<usize, ArchiveError> {
        if object >= self.count {
            return Err(ArchiveError::Malformed);
        }
        let idx = usize::try_from(object).map_err(|_| ArchiveError::Malformed)?;
        let at = self
            .table
            .checked_add(idx.checked_mul(self.offset_size).ok_or(ArchiveError::Malformed)?)
            .ok_or(ArchiveError::Malformed)?;
        let end = at.checked_add(self.offset_size).ok_or(ArchiveError::Malformed)?;
        let raw = self.bytes.get(at..end).ok_or(ArchiveError::Malformed)?;
        let off = usize::try_from(be(raw).ok_or(ArchiveError::Malformed)?).map_err(|_| ArchiveError::Malformed)?;
        if off < 8 || off >= self.table {
            return Err(ArchiveError::Malformed);
        }
        Ok(off)
    }

    fn length(&self, at: usize, low: u8) -> Result<(usize, usize), ArchiveError> {
        if low != 0x0F {
            return Ok((usize::from(low), at.checked_add(1).ok_or(ArchiveError::Malformed)?));
        }
        let marker = *self.body_slice(at.checked_add(1).ok_or(ArchiveError::Malformed)?, 1)?
            .first()
            .ok_or(ArchiveError::Malformed)?;
        let power = marker & 0x0F;
        if marker >> 4 != 0x1 || power > 3 {
            return Err(ArchiveError::Malformed);
        }
        let size = 1usize << power;
        let len_start = at.checked_add(2).ok_or(ArchiveError::Malformed)?;
        let raw = self.body_slice(len_start, size)?;
        let v = be(raw).ok_or(ArchiveError::Malformed)?;
        let len = usize::try_from(v).map_err(|_| ArchiveError::LimitExceeded)?;
        Ok((len, len_start.checked_add(size).ok_or(ArchiveError::Malformed)?))
    }

    fn reference(&self, at: usize, i: usize) -> Result<u64, ArchiveError> {
        let start = at
            .checked_add(i.checked_mul(self.ref_size).ok_or(ArchiveError::Malformed)?)
            .ok_or(ArchiveError::Malformed)?;
        let raw = self.body_slice(start, self.ref_size)?;
        be(raw).ok_or(ArchiveError::Malformed)
    }

    fn object(&mut self, object: u64, depth: usize) -> Result<Value, ArchiveError> {
        if depth > MAX_DEPTH {
            return Err(ArchiveError::LimitExceeded);
        }
        if self.stack.contains(&object) {
            return Err(ArchiveError::Malformed);
        }
        self.charge_node()?;
        let at = self.offset_of(object)?;
        let marker = self.bytes[at];
        let (kind, low) = (marker >> 4, marker & 0x0F);
        self.stack.push(object);
        let result = self.decode_object(at, kind, low, depth);
        self.stack.pop();
        result
    }

    fn decode_object(&mut self, at: usize, kind: u8, low: u8, depth: usize) -> Result<Value, ArchiveError> {
        Ok(match kind {
            0x0 => match low {
                0x8 => Value::Bool(false),
                0x9 => Value::Bool(true),
                0x0 | 0xF => Value::Null,
                _ => return Err(ArchiveError::Malformed),
            },
            0x1 => {
                if low > 3 {
                    return Err(ArchiveError::Malformed);
                }
                let size = 1usize << low;
                let raw = self.body_slice(at + 1, size)?;
                let v = be(raw).ok_or(ArchiveError::Malformed)?;
                Value::Int(if size == 8 { v as i64 } else { i64::try_from(v).map_err(|_| ArchiveError::Malformed)? })
            }
            0x2 => match low {
                2 => {
                    let raw: [u8; 4] = self.body_slice(at + 1, 4)?.try_into().map_err(|_| ArchiveError::Malformed)?;
                    Value::Real(f64::from(f32::from_be_bytes(raw)))
                }
                3 => {
                    let raw: [u8; 8] = self.body_slice(at + 1, 8)?.try_into().map_err(|_| ArchiveError::Malformed)?;
                    Value::Real(f64::from_be_bytes(raw))
                }
                _ => return Err(ArchiveError::Malformed),
            },
            0x3 => {
                if low != 3 {
                    return Err(ArchiveError::Malformed);
                }
                let raw: [u8; 8] = self.body_slice(at + 1, 8)?.try_into().map_err(|_| ArchiveError::Malformed)?;
                Value::Date(f64::from_be_bytes(raw))
            }
            0x4 => {
                let (len, start) = self.length(at, low)?;
                if len > MAX_DATA_BYTES {
                    return Err(ArchiveError::LimitExceeded);
                }
                self.charge_bytes(len)?;
                Value::Data(self.body_slice(start, len)?.to_vec())
            }
            0x5 => {
                let (len, start) = self.length(at, low)?;
                if len > MAX_STRING_BYTES {
                    return Err(ArchiveError::LimitExceeded);
                }
                self.charge_bytes(len)?;
                let raw = self.body_slice(start, len)?;
                Value::String(raw.iter().map(|&b| char::from(b)).collect())
            }
            0x6 => {
                let (len, start) = self.length(at, low)?;
                let byte_len = len.checked_mul(2).ok_or(ArchiveError::LimitExceeded)?;
                if byte_len > MAX_STRING_BYTES {
                    return Err(ArchiveError::LimitExceeded);
                }
                self.charge_bytes(byte_len)?;
                let raw = self.body_slice(start, byte_len)?;
                let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                Value::String(String::from_utf16_lossy(&units))
            }
            0x8 => {
                if low > 7 {
                    return Err(ArchiveError::Malformed);
                }
                let raw = self.body_slice(at + 1, usize::from(low) + 1)?;
                Value::Uid(be(raw).ok_or(ArchiveError::Malformed)?)
            }
            0xA => {
                let (len, start) = self.length(at, low)?;
                let ref_bytes = len.checked_mul(self.ref_size).ok_or(ArchiveError::LimitExceeded)?;
                self.body_slice(start, ref_bytes)?;
                if self.nodes.saturating_add(len) > MAX_NODES {
                    return Err(ArchiveError::LimitExceeded);
                }
                self.charge_bytes(len.checked_mul(32).ok_or(ArchiveError::LimitExceeded)?)?;
                let mut items = Vec::with_capacity(len.min(1024));
                for i in 0..len {
                    let r = self.reference(start, i)?;
                    items.push(self.object(r, depth + 1)?);
                }
                Value::Array(items)
            }
            0xD => {
                let (len, start) = self.length(at, low)?;
                let half = len.checked_mul(self.ref_size).ok_or(ArchiveError::LimitExceeded)?;
                let total_ref_bytes = half.checked_mul(2).ok_or(ArchiveError::LimitExceeded)?;
                self.body_slice(start, total_ref_bytes)?;
                if self.nodes.saturating_add(len.saturating_mul(2)) > MAX_NODES {
                    return Err(ArchiveError::LimitExceeded);
                }
                self.charge_bytes(len.checked_mul(64).ok_or(ArchiveError::LimitExceeded)?)?;
                let values = start.checked_add(half).ok_or(ArchiveError::Malformed)?;
                let mut entries = HashMap::with_capacity(len.min(256));
                for i in 0..len {
                    let kr = self.reference(start, i)?;
                    let key = match self.object(kr, depth + 1)? {
                        Value::String(s) => s,
                        _ => return Err(ArchiveError::Malformed),
                    };
                    let vr = self.reference(values, i)?;
                    let val = self.object(vr, depth + 1)?;
                    entries.insert(key, val);
                }
                Value::Dict(entries)
            }
            _ => return Err(ArchiveError::Malformed),
        })
    }
}

fn be(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    Some(bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

pub struct KeyedArchive {
    objects: Vec<Value>,
    root: u64,
}

pub type ObjectList<'a> = Result<Vec<Option<KeyedObject<'a>>>, ArchiveError>;

#[derive(Clone, Copy)]
pub struct KeyedObject<'a> {
    archive: &'a KeyedArchive,
    fields: &'a Value,
}

impl KeyedArchive {
    pub fn read(bytes: &[u8], max_bytes: usize) -> Result<Self, ArchiveError> {
        let top = read_plist(bytes, max_bytes)?;
        if let Some(archiver) = top.get("$archiver").and_then(Value::as_str)
            && archiver != "NSKeyedArchiver"
        {
            return Err(ArchiveError::UnsupportedVersion);
        }
        if let Some(version) = top.get("$version").and_then(Value::as_int)
            && version != ARCHIVER_VERSION
        {
            return Err(ArchiveError::UnsupportedVersion);
        }
        let objects = match top.get("$objects") {
            Some(Value::Array(a)) => a.clone(),
            _ => return Err(ArchiveError::Malformed),
        };
        let root = top
            .get("$top")
            .and_then(|t| t.get("root"))
            .and_then(Value::as_uid)
            .ok_or(ArchiveError::Malformed)?;
        if !usize::try_from(root).is_ok_and(|idx| idx < objects.len()) {
            return Err(ArchiveError::Malformed);
        }
        Ok(Self { objects, root })
    }

    pub fn root(&self) -> Option<KeyedObject<'_>> {
        self.object(self.root)
    }

    fn object(&self, uid: u64) -> Option<KeyedObject<'_>> {
        let fields = self.objects.get(usize::try_from(uid).ok()?)?;
        matches!(fields, Value::Dict(_)).then_some(KeyedObject { archive: self, fields })
    }

    fn is_null(&self, uid: u64) -> bool {
        matches!(usize::try_from(uid).ok().and_then(|at| self.objects.get(at)), Some(Value::String(s)) if s == "$null")
    }

    pub fn follow<'a>(&'a self, value: &'a Value) -> Option<&'a Value> {
        if let Value::Uid(uid) = value { self.value(*uid) } else { Some(value) }
    }

    fn value(&self, uid: u64) -> Option<&Value> {
        match self.objects.get(usize::try_from(uid).ok()?)? {
            Value::String(s) if s == "$null" => None,
            v => Some(v),
        }
    }
}

impl<'a> KeyedObject<'a> {
    pub fn raw(&self, key: &str) -> Option<&'a Value> {
        self.archive.follow(self.fields.get(key)?)
    }

    pub fn fields(&self) -> &'a Value {
        self.fields
    }

    pub fn object(&self, key: &str) -> Option<KeyedObject<'a>> {
        self.archive.object(self.fields.get(key)?.as_uid()?)
    }

    pub fn is(&self, other: &KeyedObject<'_>) -> bool {
        std::ptr::eq(self.fields, other.fields)
    }

    pub fn real(&self, key: &str) -> Option<f64> {
        self.raw(key)?.as_real()
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.raw(key)?.as_int()
    }

    pub fn class_name(&self) -> Option<&'a str> {
        self.archive.object(self.fields.get("$class")?.as_uid()?)?.fields.get("$classname")?.as_str()
    }

    pub fn data(&self, key: &str) -> Option<&'a [u8]> {
        match self.raw(key)? {
            Value::Data(d) => Some(d),
            Value::Dict(_) => match self.object(key)?.fields.get("NS.data")? {
                Value::Data(d) => Some(d),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.fields.get(key).is_some()
    }

    pub fn checked(&self, key: &str) -> Option<Result<&'a Value, ArchiveError>> {
        match self.fields.get(key)? {
            Value::Uid(uid) if self.archive.is_null(*uid) => None,
            Value::Uid(uid) => Some(usize::try_from(*uid).ok().and_then(|at| self.archive.objects.get(at)).ok_or(ArchiveError::Malformed)),
            value => Some(Ok(value)),
        }
    }

    pub fn checked_object(&self, key: &str) -> Option<Result<KeyedObject<'a>, ArchiveError>> {
        Some(self.checked(key)?.and_then(|fields| match fields {
            Value::Dict(_) => Ok(KeyedObject { archive: self.archive, fields }),
            _ => Err(ArchiveError::Malformed),
        }))
    }

    pub fn list(&self, key: &str) -> Option<ObjectList<'a>> {
        Some(self.checked_object(key)?.and_then(|list| {
            let items = list.fields.get("NS.objects").and_then(Value::as_array).ok_or(ArchiveError::Malformed)?;
            Ok(items.iter().map(|item| self.archive.object(item.as_uid()?)).collect())
        }))
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.raw(key)?.as_bool()
    }

    pub fn string(&self, key: &str) -> Option<String> {
        match self.raw(key)? {
            Value::String(s) => Some(s.clone()),
            Value::Dict(_) => self.object(key)?.fields.get("NS.string")?.as_str().map(str::to_owned),
            _ => None,
        }
    }

    pub fn values(&self, key: &str) -> Vec<&'a Value> {
        let Some(list) = self.object(key).and_then(|o| o.fields.get("NS.objects")?.as_array()) else {
            return Vec::new();
        };
        list.iter().filter_map(|value| self.archive.follow(value)).collect()
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod writer {
    use super::Value;
    use std::collections::HashMap;

    pub fn write_plist(value: &Value) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = Vec::new();
        let count = count_objects(value);
        let ref_size = width_for(count as u64);
        flatten(value, &mut objects, ref_size);
        let mut out = b"bplist00".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for o in &objects {
            offsets.push(out.len() as u64);
            out.extend_from_slice(o);
        }
        let table = out.len() as u64;
        let offset_size = width_for(table);
        for o in offsets {
            put_be(&mut out, o, offset_size);
        }
        out.extend_from_slice(&[0; 6]);
        out.push(offset_size as u8);
        out.push(ref_size as u8);
        out.extend_from_slice(&(objects.len() as u64).to_be_bytes());
        out.extend_from_slice(&0u64.to_be_bytes());
        out.extend_from_slice(&table.to_be_bytes());
        out
    }

    fn count_objects(v: &Value) -> usize {
        match v {
            Value::Array(items) => 1 + items.iter().map(count_objects).sum::<usize>(),
            Value::Dict(entries) => 1 + entries.values().map(|v| 1 + count_objects(v)).sum::<usize>(),
            _ => 1,
        }
    }

    fn width_for(max: u64) -> usize {
        if max < 1 << 8 {
            1
        } else if max < 1 << 16 {
            2
        } else if max < 1 << 32 {
            4
        } else {
            8
        }
    }

    fn put_be(out: &mut Vec<u8>, v: u64, size: usize) {
        out.extend_from_slice(v.to_be_bytes().get(8 - size..).unwrap_or(&[]));
    }

    fn marker(kind: u8, len: usize) -> Vec<u8> {
        if len < 15 {
            return vec![(kind << 4) | len as u8];
        }
        let size = width_for(len as u64);
        let power = size.trailing_zeros() as u8;
        let mut o = vec![(kind << 4) | 0x0F, 0x10 | power];
        put_be(&mut o, len as u64, size);
        o
    }

    fn flatten(v: &Value, objects: &mut Vec<Vec<u8>>, ref_size: usize) -> u64 {
        let index = objects.len();
        objects.push(Vec::new());
        let body = match v {
            Value::Null => vec![0x00],
            Value::Bool(b) => vec![if *b { 0x09 } else { 0x08 }],
            Value::Int(i) => {
                let mut o = Vec::new();
                if *i >= 0 && *i < 1 << 8 {
                    o.push(0x10);
                    o.push(*i as u8);
                } else if *i >= 0 && *i < 1 << 16 {
                    o.push(0x11);
                    o.extend_from_slice(&(*i as u16).to_be_bytes());
                } else if *i >= 0 && *i < 1 << 32 {
                    o.push(0x12);
                    o.extend_from_slice(&(*i as u32).to_be_bytes());
                } else {
                    o.push(0x13);
                    o.extend_from_slice(&i.to_be_bytes());
                }
                o
            }
            Value::Real(r) => {
                let mut o = vec![0x23];
                o.extend_from_slice(&r.to_be_bytes());
                o
            }
            Value::Date(d) => {
                let mut o = vec![0x33];
                o.extend_from_slice(&d.to_be_bytes());
                o
            }
            Value::Data(d) => {
                let mut o = marker(0x4, d.len());
                o.extend_from_slice(d);
                o
            }
            Value::String(s) => {
                if s.is_ascii() {
                    let mut o = marker(0x5, s.len());
                    o.extend_from_slice(s.as_bytes());
                    o
                } else {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    let mut o = marker(0x6, units.len());
                    for u in units {
                        o.extend_from_slice(&u.to_be_bytes());
                    }
                    o
                }
            }
            Value::Uid(u) => {
                let size = width_for(*u);
                let mut o = vec![0x80 | (size as u8 - 1)];
                put_be(&mut o, *u, size);
                o
            }
            Value::Array(items) => {
                let refs: Vec<u64> = items.iter().map(|i| flatten(i, objects, ref_size)).collect();
                let mut o = marker(0xA, refs.len());
                for r in refs {
                    put_be(&mut o, r, ref_size);
                }
                o
            }
            Value::Dict(entries) => {
                let mut sorted: Vec<(&String, &Value)> = entries.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(b.0));
                let keys: Vec<u64> =
                    sorted.iter().map(|(k, _)| flatten(&Value::String((*k).clone()), objects, ref_size)).collect();
                let values: Vec<u64> = sorted.iter().map(|(_, v)| flatten(v, objects, ref_size)).collect();
                let mut o = marker(0xD, keys.len());
                for r in keys.into_iter().chain(values) {
                    put_be(&mut o, r, ref_size);
                }
                o
            }
        };
        objects[index] = body;
        index as u64
    }

    pub struct ArchiveBuilder {
        objects: Vec<Value>,
        classes: HashMap<String, u64>,
    }

    impl Default for ArchiveBuilder {
        fn default() -> Self {
            Self { objects: vec![Value::String("$null".into())], classes: HashMap::new() }
        }
    }

    impl ArchiveBuilder {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn field(&self, object: &Value, key: &str) -> Option<Value> {
            let Value::Dict(fields) = self.objects.get(usize::try_from(object.as_uid()?).ok()?)? else { return None };
            fields.get(key).cloned()
        }

        pub fn add(&mut self, v: Value) -> Value {
            self.objects.push(v);
            Value::Uid(self.objects.len() as u64 - 1)
        }

        pub fn string(&mut self, s: &str) -> Value {
            self.add(Value::String(s.to_owned()))
        }

        pub fn class(&mut self, chain: &[&str]) -> Value {
            let name = chain.first().copied().unwrap_or("NSObject");
            if let Some(&uid) = self.classes.get(name) {
                return Value::Uid(uid);
            }
            let mut d = HashMap::new();
            d.insert("$classes".into(), Value::Array(chain.iter().map(|c| Value::String((*c).into())).collect()));
            d.insert("$classname".into(), Value::String(name.into()));
            let r = self.add(Value::Dict(d));
            if let Some(uid) = r.as_uid() {
                self.classes.insert(name.into(), uid);
            }
            r
        }

        pub fn object(&mut self, chain: &[&str], fields: Vec<(&str, Value)>) -> Value {
            let class = self.class(chain);
            let mut entries: HashMap<String, Value> =
                fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            entries.insert("$class".into(), class);
            self.add(Value::Dict(entries))
        }

        pub fn array(&mut self, items: Vec<Value>) -> Value {
            self.object(&["NSArray", "NSObject"], vec![("NS.objects", Value::Array(items))])
        }

        pub fn finish_version(self, root: Value, version: i64) -> Vec<u8> {
            let mut top = HashMap::new();
            top.insert("root".into(), root);
            let mut dict = HashMap::new();
            dict.insert("$version".into(), Value::Int(version));
            dict.insert("$archiver".into(), Value::String("NSKeyedArchiver".into()));
            dict.insert("$top".into(), Value::Dict(top));
            dict.insert("$objects".into(), Value::Array(self.objects));
            write_plist(&Value::Dict(dict))
        }
    }
}
