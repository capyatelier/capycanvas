#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Real(v) if v.is_finite() => Some(*v as i64),
            _ => None,
        }
    }
    pub fn as_real(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Real(v) if v.is_finite() => Some(*v),
            _ => None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self { Self::Text(t) => Some(t), _ => None }
    }
    pub fn as_blob(&self) -> Option<&[u8]> {
        match self { Self::Blob(b) => Some(b), _ => None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

impl Table {
    pub fn col(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.eq_ignore_ascii_case(name))
    }
    pub fn get<'a>(&self, row: &'a [Value], name: &str) -> Option<&'a Value> {
        row.get(self.col(name)?)
    }
}

pub struct Database<'a> {
    bytes: &'a [u8],
    page_size: usize,
    usable: usize,
    utf16: Option<bool>,
}

const MOST_ROWS: usize = 100_000;
const MOST_PAYLOAD: usize = 64 << 20;

pub fn open(bytes: &[u8]) -> Option<Database<'_>> {
    if bytes.get(..16)? != b"SQLite format 3\0" { return None; }
    let size = u16::from_be_bytes([*bytes.get(16)?, *bytes.get(17)?]);
    let page_size = if size == 1 { 65536 } else { usize::from(size) };
    if page_size < 512 || !page_size.is_power_of_two() { return None; }
    let reserved = usize::from(*bytes.get(20)?);
    let usable = page_size.checked_sub(reserved).filter(|u| *u >= 480)?;
    let utf16 = match u32::from_be_bytes(bytes.get(56..60)?.try_into().ok()?) {
        2 => Some(false),
        3 => Some(true),
        _ => None,
    };
    Some(Database { bytes, page_size, usable, utf16 })
}

pub fn has_csp_schema(bytes: &[u8]) -> bool {
    if let Some(db) = open(bytes) {
        let schema = db.rows(1);
        let has = |name: &str| schema.iter().any(|(_, r)| {
            r.first().and_then(Value::as_text) == Some("table")
                && r.get(1).and_then(Value::as_text).is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        if has("Node") && (has("Variant") || has("Manager")) { return true; }
    }
    bytes.get(..16) == Some(b"SQLite format 3\0".as_slice())
        && bytes.windows(17).any(|w| w.eq_ignore_ascii_case(b"CREATE TABLE Node"))
        && (bytes.windows(20).any(|w| w.eq_ignore_ascii_case(b"CREATE TABLE Variant"))
            || bytes.windows(20).any(|w| w.eq_ignore_ascii_case(b"CREATE TABLE Manager")))
}

impl Database<'_> {
    pub fn table(&self, name: &str) -> Option<Table> {
        let schema = self.rows(1);
        let entry = schema.iter().find(|(_, r)| {
            r.first().and_then(Value::as_text) == Some("table")
                && r.get(1).and_then(Value::as_text).is_some_and(|n| n.eq_ignore_ascii_case(name))
        })?;
        let root = u32::try_from(entry.1.get(3)?.as_int()?).ok()?;
        let sql = entry.1.get(4).and_then(Value::as_text).unwrap_or_default();
        let (columns, rowid) = columns(sql);
        let rows = self.rows(root).into_iter().map(|(id, mut row)| {
            if let Some(slot) = rowid.and_then(|at| row.get_mut(at)).filter(|v| **v == Value::Null) {
                *slot = Value::Int(id);
            }
            row
        }).collect();
        Some(Table { columns, rows })
    }

    fn page(&self, n: u32) -> Option<&[u8]> {
        let start = (n as usize).checked_sub(1)?.checked_mul(self.page_size)?;
        self.bytes.get(start..start.checked_add(self.page_size)?)
    }

    fn rows(&self, root: u32) -> Vec<(i64, Vec<Value>)> {
        let mut out = Vec::new();
        let mut seen = vec![false; self.bytes.len() / self.page_size + 1];
        let mut pending = vec![root];
        let mut payload_budget = self.bytes.len().min(MOST_PAYLOAD);
        let mut value_budget = payload_budget;
        while let Some(n) = pending.pop() {
            if out.len() >= MOST_ROWS || payload_budget == 0 || value_budget == 0 { break; }
            match seen.get_mut(n as usize) {
                Some(s) if !*s => *s = true,
                _ => continue,
            }
            let Some(page) = self.page(n) else { continue };
            let h = if n == 1 { 100 } else { 0 };
            let (Some(&kind), Some(count)) = (page.get(h), be16(page, h + 3)) else { continue };
            match kind {
                0x05 => {
                    let mut children: Vec<u32> = (0..count)
                        .filter_map(|i| be16(page, h + 12 + 2 * usize::from(i)).and_then(|at| be32(page, usize::from(at))))
                        .collect();
                    children.extend(be32(page, h + 8));
                    pending.extend(children.into_iter().rev());
                }
                0x0D => {
                    for i in 0..count {
                        let Some(at) = be16(page, h + 8 + 2 * usize::from(i)) else { break };
                        if out.len() >= MOST_ROWS || payload_budget == 0 || value_budget == 0 { break; }
                        if let Some(row) = self.cell(page, usize::from(at), &mut payload_budget, &mut value_budget) { out.push(row); }
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn cell(&self, page: &[u8], at: usize, payload_budget: &mut usize, value_budget: &mut usize) -> Option<(i64, Vec<Value>)> {
        let (len, a) = varint(page, at)?;
        let (id, b) = varint(page, at.checked_add(a)?)?;
        let len = usize::try_from(len).ok().filter(|l| *l <= MOST_PAYLOAD && *l <= *payload_budget)?;
        let start = at.checked_add(a)?.checked_add(b)?;
        let u = self.usable;
        let most_here = u - 35;
        let local = if len <= most_here {
            len
        } else {
            let least = (u - 12) * 32 / 255 - 23;
            let k = least + (len - least) % (u - 4);
            if k <= most_here { k } else { least }
        };
        *payload_budget = payload_budget.saturating_sub(len.max(1));
        let mut payload = page.get(start..start.checked_add(local)?)?.to_vec();
        let mut next = if local < len { be32(page, start.checked_add(local)?)? } else { 0 };
        let mut hops = 0;
        while payload.len() < len && next != 0 && hops < self.bytes.len() / self.page_size {
            let over = self.page(next)?;
            let take = (len - payload.len()).min(u - 4);
            payload.extend_from_slice(over.get(4..4 + take)?);
            next = be32(over, 0)?;
            hops += 1;
        }
        if payload.len() < len { return None; }
        Some((id, self.record(&payload, value_budget)?))
    }

    fn record(&self, payload: &[u8], budget: &mut usize) -> Option<Vec<Value>> {
        let (header, mut at) = varint(payload, 0)?;
        let header = usize::try_from(header).ok()?;
        if header < at || header > payload.len() { return None; }
        let mut body = header;
        let mut values = Vec::new();
        while at < header {
            let (kind, n) = varint(payload, at)?;
            at = at.checked_add(n)?;
            if at > header { return None; }
            let (value, used, owned) = match kind {
                0 => (Value::Null, 0, 0),
                1..=6 => {
                    let size = match kind { 5 => 6, 6 => 8, k => k as usize };
                    let bytes = payload.get(body..body.checked_add(size)?)?;
                    let mut v: i64 = if bytes.first().is_some_and(|b| b & 0x80 != 0) { -1 } else { 0 };
                    for &b in bytes { v = (v << 8) | i64::from(b); }
                    (Value::Int(v), size, 0)
                }
                7 => {
                    let bytes = payload.get(body..body.checked_add(8)?)?;
                    (Value::Real(f64::from_be_bytes(bytes.try_into().ok()?)), 8, 0)
                }
                8 => (Value::Int(0), 0, 0),
                9 => (Value::Int(1), 0, 0),
                k if k >= 12 && k % 2 == 0 => {
                    let size = usize::try_from((k - 12) / 2).ok()?;
                    let bytes = payload.get(body..body.checked_add(size)?)?;
                    (Value::Blob(bytes.to_vec()), size, size)
                }
                k if k >= 13 => {
                    let size = usize::try_from((k - 13) / 2).ok()?;
                    let text = self.text(payload.get(body..body.checked_add(size)?)?);
                    let owned = text.len();
                    (Value::Text(text), size, owned)
                }
                _ => return None,
            };
            let cost = size_of::<Value>().checked_add(owned)?;
            *budget = budget.checked_sub(cost)?;
            body = body.checked_add(used)?;
            values.push(value);
        }
        Some(values)
    }

    fn text(&self, bytes: &[u8]) -> String {
        match self.utf16 {
            None => String::from_utf8_lossy(bytes).into_owned(),
            Some(big) => {
                let units: Vec<u16> = bytes.as_chunks::<2>().0.iter()
                    .map(|c| if big { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) }).collect();
                String::from_utf16_lossy(&units)
            }
        }
    }
}

fn columns(sql: &str) -> (Vec<String>, Option<usize>) {
    let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) else { return (Vec::new(), None) };
    let inside = sql.get(open + 1..close).unwrap_or_default();
    let (mut parts, mut depth, mut from) = (Vec::new(), 0i32, 0usize);
    for (i, c) in inside.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => { parts.push(inside.get(from..i).unwrap_or_default()); from = i + 1; }
            _ => {}
        }
    }
    parts.push(inside.get(from..).unwrap_or_default());
    let unquote = |s: &str| s.trim().trim_matches(|c| matches!(c, '"' | '`' | '[' | ']' | '\'')).to_owned();
    let (mut names, mut integer, mut rowid, mut table_key) = (Vec::new(), Vec::new(), None, Vec::new());
    for part in parts {
        let flat = part.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_uppercase();
        let key = flat.find("PRIMARY KEY").and_then(|at| flat.get(at + "PRIMARY KEY".len()..));
        let word: String = flat.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if ["PRIMARY", "UNIQUE", "CHECK", "FOREIGN", "CONSTRAINT"].contains(&word.as_str()) {
            if let Some(list) = key.and_then(|k| k.split_once('(')).and_then(|(_, l)| l.split_once(')')).map(|(l, _)| l) {
                table_key = list.split(',').map(|c| unquote(c.split_whitespace().next().unwrap_or_default())).collect();
            }
            continue;
        }
        let mut words = part.split_whitespace();
        let name = unquote(words.next().unwrap_or_default());
        let is_integer = words.next().is_some_and(|t| t.eq_ignore_ascii_case("INTEGER"));
        if is_integer && key.is_some_and(|k| !k.trim_start().starts_with("DESC")) { rowid = Some(names.len()); }
        names.push(name);
        integer.push(is_integer);
    }
    if rowid.is_none() && let [only] = table_key.as_slice() {
        rowid = names.iter().position(|n| n.eq_ignore_ascii_case(only)).filter(|&at| integer.get(at) == Some(&true));
    }
    (names, rowid)
}

fn be16(b: &[u8], at: usize) -> Option<u16> { Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?])) }
fn be32(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?)) }

fn varint(b: &[u8], at: usize) -> Option<(i64, usize)> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let byte = *b.get(at + i)?;
        if i == 8 { return Some((((v << 8) | u64::from(byte)) as i64, 9)); }
        v = (v << 7) | u64::from(byte & 0x7F);
        if byte & 0x80 == 0 { return Some((v as i64, i + 1)); }
    }
    None
}

#[cfg(test)]
pub(crate) fn test_database(tables: &[(&str, &str, Vec<Vec<Value>>)]) -> Vec<u8> {
    const PAGE: usize = 16384;
    fn put_varint(out: &mut Vec<u8>, mut v: u64) {
        let mut bytes = vec![(v & 0x7F) as u8];
        v >>= 7;
        while v > 0 { bytes.push((v & 0x7F) as u8 | 0x80); v >>= 7; }
        out.extend(bytes.iter().rev());
    }
    fn record(values: &[Value]) -> Vec<u8> {
        let (mut types, mut body) = (Vec::new(), Vec::new());
        for v in values {
            match v {
                Value::Null => put_varint(&mut types, 0),
                Value::Int(i) => { put_varint(&mut types, 6); body.extend_from_slice(&i.to_be_bytes()); }
                Value::Real(r) => { put_varint(&mut types, 7); body.extend_from_slice(&r.to_be_bytes()); }
                Value::Text(t) => { put_varint(&mut types, 13 + 2 * t.len() as u64); body.extend_from_slice(t.as_bytes()); }
                Value::Blob(b) => { put_varint(&mut types, 12 + 2 * b.len() as u64); body.extend_from_slice(b); }
            }
        }
        let mut out = Vec::new();
        let mut hlen = types.len() as u64 + 1;
        let mut tmp = Vec::new();
        put_varint(&mut tmp, hlen);
        if tmp.len() > 1 { hlen = types.len() as u64 + tmp.len() as u64; }
        put_varint(&mut out, hlen);
        out.extend(types);
        out.extend(body);
        out
    }
    let mut pages: Vec<Vec<u8>> = vec![Vec::new(); 1 + tables.len()];
    let leaf = |pages: &mut Vec<Vec<u8>>, n: usize, rows: Vec<Vec<Value>>| {
        let h = if n == 0 { 100 } else { 0 };
        let mut page = vec![0u8; PAGE];
        let mut cells = Vec::new();
        for (id, row) in rows.iter().enumerate() {
            let payload = record(row);
            let mut cell = Vec::new();
            put_varint(&mut cell, payload.len() as u64);
            put_varint(&mut cell, id as u64 + 1);
            let (u, most, least) = (PAGE, PAGE - 35, (PAGE - 12) * 32 / 255 - 23);
            if payload.len() <= most {
                cell.extend(&payload);
            } else {
                let k = least + (payload.len() - least) % (u - 4);
                let local = if k <= most { k } else { least };
                cell.extend(&payload[..local]);
                let mut rest = &payload[local..];
                cell.extend_from_slice(&((pages.len() + 1) as u32).to_be_bytes());
                while !rest.is_empty() {
                    let take = rest.len().min(u - 4);
                    let mut over = vec![0u8; PAGE];
                    let next = if rest.len() > take { pages.len() + 2 } else { 0 };
                    over[..4].copy_from_slice(&(next as u32).to_be_bytes());
                    over[4..4 + take].copy_from_slice(&rest[..take]);
                    pages.push(over);
                    rest = &rest[take..];
                }
            }
            cells.push(cell);
        }
        page[h] = 0x0D;
        page[h + 3..h + 5].copy_from_slice(&(cells.len() as u16).to_be_bytes());
        let mut end = PAGE;
        for (i, cell) in cells.iter().enumerate() {
            end -= cell.len();
            page[end..end + cell.len()].copy_from_slice(cell);
            page[h + 8 + 2 * i..h + 10 + 2 * i].copy_from_slice(&(end as u16).to_be_bytes());
        }
        page[h + 5..h + 7].copy_from_slice(&(end as u16).to_be_bytes());
        pages[n] = page;
    };
    let schema: Vec<Vec<Value>> = tables.iter().enumerate().map(|(i, (name, sql, _))| vec![
        Value::Text("table".into()), Value::Text((*name).into()), Value::Text((*name).into()),
        Value::Int(i as i64 + 2), Value::Text((*sql).into()),
    ]).collect();
    for (i, (_, _, rows)) in tables.iter().enumerate() { leaf(&mut pages, i + 1, rows.clone()); }
    leaf(&mut pages, 0, schema);
    let mut out = pages.concat();
    out[..16].copy_from_slice(b"SQLite format 3\0");
    out[16..18].copy_from_slice(&(PAGE as u16).to_be_bytes());
    out[56..60].copy_from_slice(&1u32.to_be_bytes());
    out
}
