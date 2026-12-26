use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub enum Value { Null, Int(i64), Real(f64), Text(String), Blob(Vec<u8>) }

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self { Self::Int(v) => Some(*v), Self::Real(v) if v.is_finite() => Some(*v as i64), _ => None }
    }
    pub fn as_real(&self) -> Option<f64> {
        match self { Self::Int(v) => Some(*v as f64), Self::Real(v) if v.is_finite() => Some(*v), _ => None }
    }
    pub fn as_text(&self) -> Option<&str> { match self { Self::Text(t) => Some(t), _ => None } }
    pub fn as_blob(&self) -> Option<&[u8]> { match self { Self::Blob(b) => Some(b), _ => None } }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table { pub columns: Vec<String>, pub rows: Vec<Vec<Value>> }

impl Table {
    pub fn col(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.eq_ignore_ascii_case(name))
    }
    pub fn get<'a>(&self, row: &'a [Value], name: &str) -> Option<&'a Value> { row.get(self.col(name)?) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqliteReadError { Cancelled, LimitExceeded }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SqliteLimits {
    pub max_rows: usize,
    pub max_payload_bytes: usize,
    pub max_value_bytes: usize,
    pub max_live_bytes: usize,
}

impl SqliteLimits {
    pub fn with_budget(budget_bytes: u64) -> Self {
        let cap = usize::try_from(budget_bytes).unwrap_or(usize::MAX);
        Self { max_rows: MOST_ROWS, max_payload_bytes: cap, max_value_bytes: cap, max_live_bytes: cap }
    }
}

struct Allowance { values: usize, live: usize }

impl Allowance {
    fn spent(&self) -> bool { self.values == 0 || self.live == 0 }

    fn left(&self) -> usize { self.values.min(self.live) }

    fn charge(&mut self, cost: usize) -> Result<(), SqliteReadError> {
        if cost > self.left() { return Err(SqliteReadError::LimitExceeded); }
        self.values -= cost;
        self.live -= cost;
        Ok(())
    }
}

pub struct Database<'a> { bytes: &'a [u8], page_size: usize, usable: usize, utf16: Option<bool> }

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

pub fn open_without_header(bytes: &[u8]) -> Option<Database<'_>> {
    (9..=16).map(|shift| Database { bytes, page_size: 1 << shift, usable: 1 << shift, utf16: None })
        .max_by_key(Database::btree_pages)
        .filter(|db| db.btree_pages() > 0)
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
    fn default_limits(&self) -> SqliteLimits {
        let cap = self.bytes.len().min(MOST_PAYLOAD);
        SqliteLimits { max_rows: MOST_ROWS, max_payload_bytes: cap, max_value_bytes: cap, max_live_bytes: cap.saturating_mul(2) }
    }

    pub fn table(&self, name: &str) -> Option<Table> {
        self.table_inner(name, self.default_limits(), false, &mut || false).ok().flatten()
    }

    pub fn table_limited(&self, name: &str, limits: SqliteLimits, cancelled: &AtomicBool) -> Result<Option<Table>, SqliteReadError> {
        self.table_limited_with(name, limits, &mut || cancelled.load(Ordering::Relaxed))
    }

    pub(crate) fn table_limited_with(&self, name: &str, limits: SqliteLimits, poll: &mut dyn FnMut() -> bool) -> Result<Option<Table>, SqliteReadError> {
        self.table_inner(name, limits, true, poll)
    }

    pub fn scan_leaf_rows(&self, cancelled: &AtomicBool, mut visit: impl FnMut(Vec<Value>)) {
        let limits = self.default_limits();
        let leaves = (2..=self.page_count()).filter_map(|n| self.page(n)).filter(|page| page.first() == Some(&0x0D));
        for page in leaves {
            for at in (0..be16(page, 3).unwrap_or(0)).map_while(|i| be16(page, 8 + 2 * usize::from(i))) {
                let (mut payload, mut allowance) = (limits.max_payload_bytes, Allowance { values: limits.max_value_bytes, live: limits.max_live_bytes });
                match self.cell(page, usize::from(at), limits.max_payload_bytes, &mut payload, &mut allowance, &mut || cancelled.load(Ordering::Relaxed)) {
                    Ok(Some((_, row))) => visit(row),
                    Err(SqliteReadError::Cancelled) => return,
                    _ => {}
                }
            }
        }
    }

    fn page_count(&self) -> u32 { u32::try_from(self.bytes.len() / self.page_size).unwrap_or(u32::MAX) }

    fn btree_pages(&self) -> usize {
        (2..=self.page_count()).filter_map(|n| self.page(n)).filter(|page| {
            let (Some(&kind), Some(cells), Some(start)) = (page.first(), be16(page, 3), be16(page, 5)) else { return false };
            let start = if start == 0 { 65536 } else { usize::from(start) };
            matches!(kind, 0x02 | 0x05 | 0x0A | 0x0D) && cells > 0 && 8 + 2 * usize::from(cells) <= start && start <= page.len()
        }).count()
    }

    fn table_inner(&self, name: &str, limits: SqliteLimits, strict: bool, poll: &mut dyn FnMut() -> bool) -> Result<Option<Table>, SqliteReadError> {
        let schema = self.rows_inner(1, limits, strict, poll)?;
        let Some(entry) = schema.iter().find(|(_, r)| {
            r.first().and_then(Value::as_text) == Some("table")
                && r.get(1).and_then(Value::as_text).is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) else { return Ok(None); };
        let Some(root) = entry.1.get(3).and_then(Value::as_int).and_then(|v| u32::try_from(v).ok()) else { return Ok(None); };
        let sql = entry.1.get(4).and_then(Value::as_text).unwrap_or_default();
        let (columns, rowid) = columns(sql);
        drop(schema);
        let rows = self.rows_inner(root, limits, strict, poll)?.into_iter().map(|(id, mut row)| {
            if let Some(slot) = rowid.and_then(|at| row.get_mut(at)).filter(|v| **v == Value::Null) { *slot = Value::Int(id); }
            row
        }).collect();
        Ok(Some(Table { columns, rows }))
    }

    fn page(&self, n: u32) -> Option<&[u8]> {
        let start = (n as usize).checked_sub(1)?.checked_mul(self.page_size)?;
        self.bytes.get(start..start.checked_add(self.page_size)?)
    }

    fn rows(&self, root: u32) -> Vec<(i64, Vec<Value>)> {
        self.rows_inner(root, self.default_limits(), false, &mut || false).unwrap_or_default()
    }

    fn rows_inner(&self, root: u32, limits: SqliteLimits, strict: bool, poll: &mut dyn FnMut() -> bool) -> Result<Vec<(i64, Vec<Value>)>, SqliteReadError> {
        let mut out = Vec::new();
        let mut seen = vec![false; self.bytes.len() / self.page_size + 1];
        let mut pending = vec![root];
        let mut payload_budget = limits.max_payload_bytes;
        let mut allowance = Allowance { values: limits.max_value_bytes, live: limits.max_live_bytes };
        while let Some(n) = pending.pop() {
            if poll() { return Err(SqliteReadError::Cancelled); }
            if out.len() >= limits.max_rows || payload_budget == 0 || allowance.spent() {
                return if strict { Err(SqliteReadError::LimitExceeded) } else { Ok(out) };
            }
            match seen.get_mut(n as usize) { Some(s) if !*s => *s = true, _ => continue }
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
                        if i & 63 == 0 && poll() { return Err(SqliteReadError::Cancelled); }
                        let Some(at) = be16(page, h + 8 + 2 * usize::from(i)) else { break };
                        if out.len() >= limits.max_rows || payload_budget == 0 || allowance.spent() {
                            return if strict { Err(SqliteReadError::LimitExceeded) } else { Ok(out) };
                        }
                        match self.cell(page, usize::from(at), limits.max_payload_bytes, &mut payload_budget, &mut allowance, poll) {
                            Ok(Some(row)) => out.push(row),
                            Ok(None) => {}
                            Err(err) if strict => return Err(err),
                            Err(_) => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn cell(&self, page: &[u8], at: usize, max_payload: usize, payload_budget: &mut usize, allowance: &mut Allowance, poll: &mut dyn FnMut() -> bool) -> Result<Option<(i64, Vec<Value>)>, SqliteReadError> {
        let Some((len, a)) = varint(page, at) else { return Ok(None) };
        let Some((id, b)) = at.checked_add(a).and_then(|p| varint(page, p)) else { return Ok(None) };
        let Ok(len) = usize::try_from(len) else { return Ok(None) };
        if len > max_payload || len > *payload_budget { return Err(SqliteReadError::LimitExceeded); }
        let Some(start) = at.checked_add(a).and_then(|p| p.checked_add(b)) else { return Ok(None) };
        let (u, most_here) = (self.usable, self.usable - 35);
        let local = if len <= most_here {
            len
        } else {
            let least = (u - 12) * 32 / 255 - 23;
            let k = least + (len - least) % (u - 4);
            if k <= most_here { k } else { least }
        };
        let Some(head) = start.checked_add(local).and_then(|end| page.get(start..end)) else { return Ok(None) };
        let first_over = if local < len {
            match start.checked_add(local).and_then(|p| be32(page, p)) {
                Some(p) if p != 0 => p,
                _ => return Ok(None),
            }
        } else {
            0
        };
        let total_pages = self.bytes.len() / self.page_size;
        if local < len {
            let max_over_bytes = total_pages.saturating_sub(1).saturating_mul(u - 4);
            if len - local > max_over_bytes { return Ok(None); }
            let (mut rem, mut cur, mut hops) = (len - local, first_over, 0usize);
            while rem > 0 {
                if hops & 63 == 0 && poll() { return Err(SqliteReadError::Cancelled); }
                if cur == 0 || hops >= total_pages { return Ok(None); }
                let Some(over) = self.page(cur) else { return Ok(None) };
                let take = rem.min(u - 4);
                if over.get(4..4 + take).is_none() { return Ok(None); }
                rem -= take;
                cur = match be32(over, 0) { Some(p) => p, None => return Ok(None) };
                hops += 1;
            }
            if cur != 0 { return Ok(None); }
        }
        allowance.live = allowance.live.checked_sub(len).ok_or(SqliteReadError::LimitExceeded)?;
        *payload_budget = payload_budget.saturating_sub(len.max(1));
        let parsed = self.payload(head, first_over, len, poll).and_then(|payload| match payload {
            Some(payload) => self.record(&payload, allowance),
            None => Ok(None),
        });
        allowance.live = allowance.live.saturating_add(len);
        Ok(parsed?.map(|values| (id, values)))
    }

    fn payload(&self, head: &[u8], first_over: u32, len: usize, poll: &mut dyn FnMut() -> bool) -> Result<Option<Vec<u8>>, SqliteReadError> {
        let mut payload = Vec::new();
        payload.try_reserve_exact(len).map_err(|_| SqliteReadError::LimitExceeded)?;
        payload.extend_from_slice(head);
        let (mut next, mut hops, total_pages) = (first_over, 0usize, self.bytes.len() / self.page_size);
        while payload.len() < len && next != 0 && hops < total_pages {
            if hops & 63 == 0 && poll() { return Err(SqliteReadError::Cancelled); }
            let Some(over) = self.page(next) else { return Ok(None) };
            let take = (len - payload.len()).min(self.usable - 4);
            let Some(chunk) = over.get(4..4 + take) else { return Ok(None) };
            payload.extend_from_slice(chunk);
            let Some(next_page) = be32(over, 0) else { return Ok(None) };
            next = next_page;
            hops += 1;
        }
        Ok((payload.len() == len).then_some(payload))
    }

    fn record(&self, payload: &[u8], allowance: &mut Allowance) -> Result<Option<Vec<Value>>, SqliteReadError> {
        let Some((header, mut at)) = varint(payload, 0) else { return Ok(None) };
        let Ok(header) = usize::try_from(header) else { return Ok(None) };
        if header < at || header > payload.len() { return Ok(None); }
        let (mut body, mut values) = (header, Vec::new());
        while at < header {
            let Some((kind, n)) = varint(payload, at) else { return Ok(None) };
            let Some(next_at) = at.checked_add(n) else { return Ok(None) };
            at = next_at;
            if at > header { return Ok(None); }
            let (value, used) = match kind {
                0 => {
                    allowance.charge(size_of::<Value>())?;
                    (Value::Null, 0)
                }
                1..=6 => {
                    let size = match kind { 5 => 6, 6 => 8, k => k as usize };
                    let Some(bytes) = body.checked_add(size).and_then(|e| payload.get(body..e)) else { return Ok(None) };
                    allowance.charge(size_of::<Value>())?;
                    let mut v: i64 = if bytes.first().is_some_and(|b| b & 0x80 != 0) { -1 } else { 0 };
                    for &b in bytes { v = (v << 8) | i64::from(b); }
                    (Value::Int(v), size)
                }
                7 => {
                    let Some(bytes) = body.checked_add(8).and_then(|e| payload.get(body..e)) else { return Ok(None) };
                    let Ok(arr) = bytes.try_into() else { return Ok(None) };
                    allowance.charge(size_of::<Value>())?;
                    (Value::Real(f64::from_be_bytes(arr)), 8)
                }
                8 => {
                    allowance.charge(size_of::<Value>())?;
                    (Value::Int(0), 0)
                }
                9 => {
                    allowance.charge(size_of::<Value>())?;
                    (Value::Int(1), 0)
                }
                k if k >= 12 && k % 2 == 0 => {
                    let Ok(size) = usize::try_from((k - 12) / 2) else { return Ok(None) };
                    let Some(bytes) = body.checked_add(size).and_then(|e| payload.get(body..e)) else { return Ok(None) };
                    let cost = size_of::<Value>().checked_add(size).ok_or(SqliteReadError::LimitExceeded)?;
                    allowance.charge(cost)?;
                    let mut owned = Vec::new();
                    owned.try_reserve_exact(size).map_err(|_| SqliteReadError::LimitExceeded)?;
                    owned.extend_from_slice(bytes);
                    (Value::Blob(owned), size)
                }
                k if k >= 13 => {
                    let Ok(size) = usize::try_from((k - 13) / 2) else { return Ok(None) };
                    let Some(bytes) = body.checked_add(size).and_then(|e| payload.get(body..e)) else { return Ok(None) };
                    let reserved = size_of::<Value>().checked_add(size).ok_or(SqliteReadError::LimitExceeded)?;
                    if allowance.left() < reserved { return Err(SqliteReadError::LimitExceeded); }
                    let text = self.text(bytes);
                    let actual_cost = size_of::<Value>().checked_add(text.len()).ok_or(SqliteReadError::LimitExceeded)?;
                    allowance.charge(actual_cost)?;
                    (Value::Text(text), size)
                }
                _ => return Ok(None),
            };
            let Some(next_body) = body.checked_add(used) else { return Ok(None) };
            body = next_body;
            values.push(value);
        }
        Ok(Some(values))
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

#[cfg(any(test, feature = "test-support"))]
pub fn test_database(tables: &[(&str, &str, Vec<Vec<Value>>)]) -> Vec<u8> {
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
    let pack_leaf = |h: usize, cells: &[Vec<u8>]| {
        let mut page = vec![0u8; PAGE];
        page[h] = 0x0D;
        page[h + 3..h + 5].copy_from_slice(&(cells.len() as u16).to_be_bytes());
        let mut end = PAGE;
        for (i, cell) in cells.iter().enumerate() {
            end -= cell.len();
            page[end..end + cell.len()].copy_from_slice(cell);
            page[h + 8 + 2 * i..h + 10 + 2 * i].copy_from_slice(&(end as u16).to_be_bytes());
        }
        page[h + 5..h + 7].copy_from_slice(&(end as u16).to_be_bytes());
        page
    };
    let leaf = |pages: &mut Vec<Vec<u8>>, n: usize, rows: Vec<Vec<Value>>| {
        let h = if n == 0 { 100 } else { 0 };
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
            cells.push((id as u64 + 1, cell));
        }
        let total: usize = cells.iter().map(|(_, c)| c.len() + 2).sum();
        if h + 8 + total <= PAGE {
            let raw: Vec<Vec<u8>> = cells.into_iter().map(|(_, c)| c).collect();
            pages[n] = pack_leaf(h, &raw);
            return;
        }
        let mut children: Vec<(u32, u64)> = Vec::new();
        let (mut chunk, mut used, mut last_id) = (Vec::new(), 8usize, 0u64);
        for (id, cell) in cells {
            if !chunk.is_empty() && used + cell.len() + 2 > PAGE {
                let child_page = (pages.len() + 1) as u32;
                pages.push(pack_leaf(0, &chunk));
                children.push((child_page, last_id));
                chunk.clear();
                used = 8;
            }
            used += cell.len() + 2;
            last_id = id;
            chunk.push(cell);
        }
        let rightmost = (pages.len() + 1) as u32;
        pages.push(pack_leaf(0, &chunk));
        let mut root = vec![0u8; PAGE];
        root[h] = 0x05;
        root[h + 3..h + 5].copy_from_slice(&(children.len() as u16).to_be_bytes());
        root[h + 8..h + 12].copy_from_slice(&rightmost.to_be_bytes());
        let mut end = PAGE;
        for (i, (child_page, key)) in children.into_iter().enumerate() {
            let mut icell = child_page.to_be_bytes().to_vec();
            put_varint(&mut icell, key);
            end -= icell.len();
            root[end..end + icell.len()].copy_from_slice(&icell);
            root[h + 12 + 2 * i..h + 14 + 2 * i].copy_from_slice(&(end as u16).to_be_bytes());
        }
        root[h + 5..h + 7].copy_from_slice(&(end as u16).to_be_bytes());
        pages[n] = root;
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
