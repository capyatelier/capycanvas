use layer_color::photo::{DecodeLimits, PhotoMemoryBudget};
use layer_core::{MemoryBudget, ProjectLimits};
use std::borrow::Cow;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct SvgImportLimits {
    pub max_file_bytes: u64,
    pub max_expanded_bytes: u64,
    pub max_elements: u32,
    pub max_depth: usize,
    pub max_use_expansions: usize,
    pub max_use_depth: usize,
    pub max_entity_defs: usize,
    pub max_entity_value_bytes: usize,
    pub max_css_bytes: usize,
    pub max_css_rules: usize,
    pub max_var_depth: usize,
    pub max_data_uri_bytes: usize,
    pub max_dimension: u32,
    pub language: Option<String>,
    pub project: ProjectLimits,
    pub photo: DecodeLimits,
}

impl SvgImportLimits {
    pub fn from_app_limits(project: ProjectLimits, photo: DecodeLimits) -> Self {
        let project_bytes = project
            .metadata_bytes
            .saturating_add(project.asset_bytes)
            .saturating_add(project.raster_bytes);
        let max_file_bytes = project_bytes.min(photo.codec_bytes as u64);
        let max_data_uri_bytes = photo.source_bytes.min(photo.codec_bytes);
        Self {
            max_file_bytes,
            max_expanded_bytes: max_file_bytes.saturating_mul(2),
            max_elements: 100_000,
            max_depth: 128,
            max_use_expansions: 10_000,
            max_use_depth: 32,
            max_entity_defs: 64,
            max_entity_value_bytes: 4096,
            max_css_bytes: 4 * 1024 * 1024,
            max_css_rules: 10_000,
            max_var_depth: 16,
            max_data_uri_bytes,
            max_dimension: project.dimension.min(photo.dimension),
            language: None,
            project,
            photo,
        }
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        let lang = language.into();
        self.language = (!lang.trim().is_empty()).then_some(lang);
        self
    }
}

impl Default for SvgImportLimits {
    fn default() -> Self {
        let photo = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(
            MemoryBudget::process().import_headroom_bytes(),
        ));
        Self::from_app_limits(ProjectLimits::for_import(), photo)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgImportError {
    Cancelled,
    PendingFonts,
    NotSvg,
    TooLarge(String),
    EntityLimitExceeded,
    DepthLimitExceeded,
    ElementLimitExceeded,
    UseLimitExceeded,
    UnsupportedDimension { width: u32, height: u32 },
    InvalidXml(String),
    InvalidSvg(String),
    Io(String),
}

impl std::fmt::Display for SvgImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("SVG import cancelled"),
            Self::PendingFonts => f.write_str("Waiting for required fonts"),
            Self::NotSvg => f.write_str("The file is not an SVG document"),
            Self::TooLarge(detail) => write!(f, "SVG exceeds size limit: {detail}"),
            Self::EntityLimitExceeded => f.write_str("SVG entity expansion exceeds safety limit"),
            Self::DepthLimitExceeded => f.write_str("SVG nesting depth exceeds limit"),
            Self::ElementLimitExceeded => f.write_str("SVG element count exceeds limit"),
            Self::UseLimitExceeded => f.write_str("SVG use expansion exceeds limit"),
            Self::UnsupportedDimension { width, height } => {
                write!(f, "SVG canvas size {width}x{height} is outside supported bounds")
            }
            Self::InvalidXml(detail) => write!(f, "SVG XML could not be parsed: {detail}"),
            Self::InvalidSvg(detail) => write!(f, "SVG could not be read: {detail}"),
            Self::Io(detail) => write!(f, "Could not read SVG input: {detail}"),
        }
    }
}

impl std::error::Error for SvgImportError {}

pub fn check_cancelled(cancelled: &AtomicBool) -> Result<(), SvgImportError> {
    if cancelled.load(Ordering::Acquire) {
        Err(SvgImportError::Cancelled)
    } else {
        Ok(())
    }
}

pub fn read_bounded(
    mut reader: impl Read,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, SvgImportError> {
    check_cancelled(cancelled)?;
    let max_bytes = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
    let mut raw = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let n = reader.read(&mut chunk).map_err(|e| SvgImportError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        if raw.len().saturating_add(n) > max_bytes {
            return Err(SvgImportError::TooLarge("file byte limit exceeded".into()));
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    if raw.starts_with(&[0x1f, 0x8b]) {
        decompress_gzip_bounded(&raw, limits, cancelled)
    } else {
        Ok(raw)
    }
}

pub fn decompress_gzip_bounded(
    compressed: &[u8],
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, SvgImportError> {
    check_cancelled(cancelled)?;
    let max_bytes = usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX);
    let mut decoder = flate2::read::GzDecoder::new(compressed);
    let mut out = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let n = decoder
            .read(&mut chunk)
            .map_err(|e| SvgImportError::InvalidSvg(format!("compressed SVG stream failed: {e}")))?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max_bytes {
            return Err(SvgImportError::TooLarge("decompressed SVG exceeds size limit".into()));
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}

pub fn maybe_svg_prefix(head: &[u8]) -> bool {
    if head.is_empty() {
        return false;
    }
    if head.starts_with(&[0x1f, 0x8b])
        || head.starts_with(&[0xEF, 0xBB, 0xBF])
        || head.starts_with(&[0xFF, 0xFE])
        || head.starts_with(&[0xFE, 0xFF])
    {
        return true;
    }
    if head.len() >= 4
        && ((matches!(head[0], b'<' | b' ' | b'\t' | b'\r' | b'\n') && head[1] == 0 && head[3] == 0)
            || (head[0] == 0 && matches!(head[1], b'<' | b' ' | b'\t' | b'\r' | b'\n') && head[2] == 0))
    {
        return true;
    }
    match head.iter().position(|b| !b.is_ascii_whitespace()) {
        Some(idx) => head[idx] == b'<',
        None => true,
    }
}

pub fn sniff_svg(prefix: &[u8]) -> bool {
    if prefix.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = flate2::read::GzDecoder::new(prefix);
        let mut buf = [0u8; 4096];
        let mut filled = 0usize;
        while filled < buf.len() {
            match decoder.read(&mut buf[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => filled += n,
            }
        }
        return filled > 0 && sniff_svg_uncompressed(&buf[..filled]);
    }
    sniff_svg_uncompressed(prefix)
}

fn sniff_svg_uncompressed(prefix: &[u8]) -> bool {
    if let Some((enc, bom_len)) = detect_utf16_encoding(prefix) {
        let slice = &prefix[bom_len..prefix.len().min(bom_len + 4096)];
        let even = slice.len() & !1;
        if even == 0 {
            return false;
        }
        let (decoded, _) = enc.decode_without_bom_handling(&slice[..even]);
        return sniff_svg_ascii_bytes(decoded.as_bytes());
    }
    let bytes = prefix.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(prefix);
    sniff_svg_ascii_bytes(bytes)
}

fn detect_utf16_encoding(bytes: &[u8]) -> Option<(&'static encoding_rs::Encoding, usize)> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Some((encoding_rs::UTF_16LE, 2));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Some((encoding_rs::UTF_16BE, 2));
    }
    if bytes.len() >= 4 {
        let is_ascii_ws_or_lt = |b: u8| matches!(b, b'<' | b' ' | b'\t' | b'\r' | b'\n');
        if is_ascii_ws_or_lt(bytes[0]) && bytes[1] == 0 && bytes[3] == 0 {
            return Some((encoding_rs::UTF_16LE, 0));
        }
        if bytes[0] == 0 && is_ascii_ws_or_lt(bytes[1]) && bytes[2] == 0 {
            return Some((encoding_rs::UTF_16BE, 0));
        }
    }
    None
}

fn sniff_svg_ascii_bytes(bytes: &[u8]) -> bool {
    let scan_len = bytes.len().min(4096);
    let slice = &bytes[..scan_len];
    let mut i = 0;
    loop {
        while i < slice.len() && slice[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= slice.len() {
            return false;
        }
        if slice[i..].starts_with(b"<?") {
            let Some(end) = find_subslice(&slice[i + 2..], b"?>") else {
                return false;
            };
            i += 2 + end + 2;
            continue;
        }
        if slice[i..].starts_with(b"<!--") {
            let Some(end) = find_subslice(&slice[i + 4..], b"-->") else {
                return false;
            };
            i += 4 + end + 3;
            continue;
        }
        if starts_with_ignore_ascii_case(&slice[i..], b"<!DOCTYPE") {
            i += 9;
            let mut bracket_depth = 0usize;
            let mut quote: Option<u8> = None;
            let mut closed = false;
            while i < slice.len() {
                let b = slice[i];
                i += 1;
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                    continue;
                }
                match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'[' => bracket_depth += 1,
                    b']' => bracket_depth = bracket_depth.saturating_sub(1),
                    b'>' if bracket_depth == 0 => {
                        closed = true;
                        break;
                    }
                    _ => {}
                }
            }
            if !closed {
                return contains_svg_doctype(&slice[..scan_len]);
            }
            continue;
        }
        if slice[i] != b'<' {
            return false;
        }
        let rest = &slice[i + 1..];
        if starts_with_svg_tag(rest) {
            return true;
        }
        if let Some(colon) = rest.iter().take(32).position(|&b| b == b':') {
            let prefix_ok = colon > 0
                && rest[..colon]
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
            if prefix_ok && starts_with_svg_tag(&rest[colon + 1..]) {
                return true;
            }
        }
        return false;
    }
}

fn contains_svg_doctype(slice: &[u8]) -> bool {
    let Some(pos) = find_ignore_ascii_case(slice, b"<!DOCTYPE") else {
        return false;
    };
    let mut after = &slice[pos + 9..];
    while let Some((&b, rest)) = after.split_first() {
        if b.is_ascii_whitespace() {
            after = rest;
        } else {
            break;
        }
    }
    starts_with_svg_tag(after)
}

fn starts_with_svg_tag(bytes: &[u8]) -> bool {
    bytes.len() >= 3
        && bytes[..3].eq_ignore_ascii_case(b"svg")
        && bytes
            .get(3)
            .is_none_or(|&b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn starts_with_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len() && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

fn find_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

pub fn preflight_xml_text<'a>(
    bytes: &'a [u8],
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Cow<'a, str>, SvgImportError> {
    check_cancelled(cancelled)?;
    if (bytes.len() as u64) > limits.max_file_bytes {
        return Err(SvgImportError::TooLarge("file byte limit exceeded".into()));
    }
    let text = decode_xml_encoding(bytes, limits)?;
    if (text.len() as u64) > limits.max_expanded_bytes {
        return Err(SvgImportError::TooLarge("decoded XML exceeds size limit".into()));
    }
    check_entities(&text, limits, cancelled)?;
    Ok(text)
}

fn decode_xml_encoding<'a>(
    bytes: &'a [u8],
    limits: &SvgImportLimits,
) -> Result<Cow<'a, str>, SvgImportError> {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let rest = &bytes[bom_len..];
        if enc == encoding_rs::UTF_8 {
            let s = std::str::from_utf8(rest)
                .map_err(|_| SvgImportError::InvalidXml("invalid UTF-8 SVG".into()))?;
            return Ok(Cow::Borrowed(s));
        }
        return decode_with_encoding(rest, enc, limits);
    }
    if let Some((enc, bom_len)) = detect_utf16_encoding(bytes) {
        return decode_with_encoding(&bytes[bom_len..], enc, limits);
    }
    if let Some(label) = xml_decl_encoding(bytes) {
        let enc = encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| {
            SvgImportError::InvalidXml(format!("unsupported SVG encoding: {label}"))
        })?;
        if enc == encoding_rs::UTF_8 {
            let s = std::str::from_utf8(bytes)
                .map_err(|_| SvgImportError::InvalidXml("invalid UTF-8 SVG".into()))?;
            return Ok(Cow::Borrowed(s));
        }
        return decode_with_encoding(bytes, enc, limits);
    }
    let s = std::str::from_utf8(bytes)
        .map_err(|_| SvgImportError::InvalidXml("SVG must be valid UTF-8 or declare its encoding".into()))?;
    Ok(Cow::Borrowed(s))
}

fn decode_with_encoding<'a>(
    bytes: &'a [u8],
    enc: &'static encoding_rs::Encoding,
    limits: &SvgImportLimits,
) -> Result<Cow<'a, str>, SvgImportError> {
    let worst_len = (bytes.len() as u64).saturating_mul(2);
    if worst_len > limits.max_expanded_bytes {
        return Err(SvgImportError::TooLarge("decoded SVG would exceed size limit".into()));
    }
    let decoded = enc
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or_else(|| {
            SvgImportError::InvalidXml(format!("invalid {} byte sequence in SVG", enc.name()))
        })?;
    Ok(decoded)
}

fn xml_decl_encoding(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(512)];
    let mut i = 0;
    while i < head.len() && head[i].is_ascii_whitespace() {
        i += 1;
    }
    if !head[i..].starts_with(b"<?xml") {
        return None;
    }
    if !head.get(i + 5).is_some_and(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let end = find_subslice(&head[i + 5..], b"?>")?;
    let decl = &head[i + 5..i + 5 + end];
    let pos = find_ignore_ascii_case(decl, b"encoding")?;
    let mut rest = &decl[pos + 8..];
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() {
            rest = tail;
        } else {
            break;
        }
    }
    let rest = rest.strip_prefix(b"=")?;
    let mut rest = rest;
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() {
            rest = tail;
        } else {
            break;
        }
    }
    let (&quote, tail) = rest.split_first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let q_end = tail.iter().position(|&b| b == quote)?;
    std::str::from_utf8(&tail[..q_end])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn check_entities(
    text: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<(), SvgImportError> {
    let bytes = text.as_bytes();
    let Some(doctype_pos) = find_ignore_ascii_case(bytes, b"<!DOCTYPE") else {
        return Ok(());
    };
    let mut i = doctype_pos + 9;
    let mut quote: Option<u8> = None;
    let mut subset_start: Option<usize> = None;
    let mut subset_end: Option<usize> = None;
    let mut depth = 0usize;
    while i < bytes.len() {
        if i % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        let b = bytes[i];
        i += 1;
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => {
                if depth == 0 {
                    subset_start = Some(i);
                }
                depth += 1;
            }
            b']' => {
                if depth == 0 {
                    return Err(SvgImportError::InvalidXml("unbalanced DOCTYPE subset".into()));
                }
                depth -= 1;
                if depth == 0 {
                    subset_end = Some(i - 1);
                }
            }
            b'>' if depth == 0 => break,
            _ => {}
        }
    }
    let (Some(start), Some(end)) = (subset_start, subset_end) else {
        return Ok(());
    };
    let subset = &text[start..end];
    let mut defs: Vec<(&str, usize)> = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = find_ignore_ascii_case(&subset.as_bytes()[cursor..], b"<!ENTITY") {
        check_cancelled(cancelled)?;
        let pos = cursor + rel + 8;
        let rest = &subset[pos..];
        let trimmed = rest.trim_start();
        if trimmed.starts_with('%') {
            return Err(SvgImportError::EntityLimitExceeded);
        }
        let name_end = trimmed
            .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '"' || c == '\'')
            .unwrap_or(trimmed.len());
        let name = &trimmed[..name_end];
        if name.is_empty() {
            return Err(SvgImportError::InvalidXml("empty ENTITY name".into()));
        }
        let after_name = trimmed[name_end..].trim_start();
        if starts_with_ignore_ascii_case(after_name.as_bytes(), b"SYSTEM")
            || starts_with_ignore_ascii_case(after_name.as_bytes(), b"PUBLIC")
        {
            return Err(SvgImportError::EntityLimitExceeded);
        }
        let Some(quote_char) = after_name.chars().next().filter(|&c| c == '"' || c == '\'') else {
            return Err(SvgImportError::InvalidXml("missing ENTITY literal".into()));
        };
        let value_rest = &after_name[1..];
        let Some(val_end) = value_rest.find(quote_char) else {
            return Err(SvgImportError::InvalidXml("unterminated ENTITY literal".into()));
        };
        let value = &value_rest[..val_end];
        if value.len() > limits.max_entity_value_bytes {
            return Err(SvgImportError::EntityLimitExceeded);
        }
        if contains_custom_entity_ref(value) {
            return Err(SvgImportError::EntityLimitExceeded);
        }
        if defs.len() >= limits.max_entity_defs {
            return Err(SvgImportError::EntityLimitExceeded);
        }
        defs.push((name, value.len()));
        let consumed = (subset.len() - value_rest.len()) + val_end + 1;
        cursor = consumed;
    }
    if defs.is_empty() {
        return Ok(());
    }
    let body = &text[i..];
    let mut expanded: u64 = text.len() as u64;
    let body_bytes = body.as_bytes();
    let mut p = 0usize;
    while p < body_bytes.len() {
        if p % 8192 == 0 {
            check_cancelled(cancelled)?;
        }
        if body_bytes[p] == b'&'
            && let Some(semi) = body_bytes[p + 1..]
                .iter()
                .take(128)
                .position(|&b| b == b';')
        {
            let ref_name = &body[p + 1..p + 1 + semi];
            if let Some(&(_, val_len)) = defs.iter().find(|&&(n, _)| n == ref_name) {
                expanded = expanded.saturating_add(val_len as u64);
                if expanded > limits.max_expanded_bytes {
                    return Err(SvgImportError::EntityLimitExceeded);
                }
            }
            p += semi + 2;
            continue;
        }
        p += 1;
    }
    Ok(())
}

fn contains_custom_entity_ref(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &bytes[i + 1..];
            let Some(semi) = rest.iter().take(128).position(|&b| b == b';') else {
                return true;
            };
            let name = &value[i + 1..i + 1 + semi];
            let builtin = matches!(name, "amp" | "lt" | "gt" | "quot" | "apos")
                || name.starts_with('#');
            if !builtin {
                return true;
            }
            i += semi + 2;
            continue;
        }
        i += 1;
    }
    false
}

pub fn is_external_reference(href: &str) -> bool {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.starts_with("data:")
}

pub fn decode_data_uri(
    uri: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<(String, Vec<u8>), SvgImportError> {
    check_cancelled(cancelled)?;
    let trimmed = uri.trim();
    if !trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return Err(SvgImportError::InvalidSvg("only data URIs are allowed".into()));
    }
    let max_encoded = limits.max_data_uri_bytes.saturating_mul(4) / 3 + 1024;
    if trimmed.len() > max_encoded {
        return Err(SvgImportError::TooLarge("embedded data URI exceeds limit".into()));
    }
    let url = data_url::DataUrl::process(trimmed)
        .map_err(|_| SvgImportError::InvalidSvg("invalid data URI".into()))?;
    let mime = format!("{}/{}", url.mime_type().type_, url.mime_type().subtype);
    let (body, _) = url
        .decode_to_vec()
        .map_err(|_| SvgImportError::InvalidSvg("could not decode data URI".into()))?;
    if body.len() > limits.max_data_uri_bytes {
        return Err(SvgImportError::TooLarge("decoded data URI exceeds limit".into()));
    }
    check_cancelled(cancelled)?;
    Ok((mime, body))
}
