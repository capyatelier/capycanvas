use crate::{FluentArgs, Localizer, MessageId};
use serde::{Deserialize, Serialize};

pub const MAX_NAME_BYTES: usize = 180;

const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL",
    "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NameError {
    Empty,
    InvalidCharacters,
    LeadingDot,
    TrailingDotOrSpace,
    Reserved,
    TooLong,
    AlreadyExists { name: String },
    StackExists { name: String },
}

impl NameError {
    pub fn message(&self, localization: &Localizer) -> String {
        match self {
            Self::Empty => localization.text(MessageId::GALLERY_ERROR_NAME_EMPTY).to_string(),
            Self::InvalidCharacters => localization.text(MessageId::GALLERY_ERROR_NAME_CHARACTERS).to_string(),
            Self::LeadingDot => localization.text(MessageId::GALLERY_ERROR_NAME_LEADING_DOT).to_string(),
            Self::TrailingDotOrSpace => localization.text(MessageId::GALLERY_ERROR_NAME_TRAILING).to_string(),
            Self::Reserved => localization.text(MessageId::GALLERY_ERROR_NAME_RESERVED).to_string(),
            Self::TooLong => localization.text(MessageId::GALLERY_ERROR_NAME_TOO_LONG).to_string(),
            Self::AlreadyExists { name } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                localization.format(MessageId::GALLERY_ERROR_NAME_EXISTS, &args)
            }
            Self::StackExists { name } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                localization.format(MessageId::GALLERY_ERROR_STACK_EXISTS, &args)
            }
        }
    }
}

pub fn is_forbidden_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

pub fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    RESERVED_WINDOWS_NAMES.iter().any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

pub fn capy_file_stem(name: &str) -> &str {
    if name.len() > 5 && name.is_char_boundary(name.len() - 5) && name[name.len() - 5..].eq_ignore_ascii_case(".capy") {
        &name[..name.len() - 5]
    } else {
        name
    }
}

pub fn validate_name(raw: &str) -> Result<String, NameError> {
    let trimmed = raw.trim_start();
    if trimmed.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if trimmed.chars().any(is_forbidden_char) {
        return Err(NameError::InvalidCharacters);
    }
    if trimmed.starts_with('.') {
        return Err(NameError::LeadingDot);
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err(NameError::TrailingDotOrSpace);
    }
    if trimmed.len() > MAX_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if is_reserved_windows_name(trimmed) {
        return Err(NameError::Reserved);
    }
    Ok(trimmed.to_owned())
}

pub fn names_collide(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
        || a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

pub fn validate_drawing_name(raw: &str, existing: &[&str], current: Option<&str>) -> Result<String, NameError> {
    let name = validate_name(raw)?;
    if existing
        .iter()
        .any(|other| Some(*other) != current && names_collide(other, &name))
    {
        return Err(NameError::AlreadyExists { name });
    }
    Ok(name)
}

pub fn validate_stack_name(raw: &str, existing: &[&str], current: Option<&str>) -> Result<String, NameError> {
    let name = validate_name(raw)?;
    if existing
        .iter()
        .any(|other| Some(*other) != current && names_collide(other, &name))
    {
        return Err(NameError::StackExists { name });
    }
    Ok(name)
}

pub const MAX_FOLDER_DEPTH: usize = 8;
pub const MAX_LISTED_FOLDERS: usize = 2_000;

const PACKAGE_EXTENSIONS: &[&str] = &[
    "app", "appex", "bundle", "framework", "plugin", "kext", "pkg", "photoslibrary", "photolibrary",
    "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle", "lrlibrary", "lrdata", "xcodeproj",
    "xcworkspace", "xcassets", "rtfd", "pages", "numbers", "key", "logicx", "band",
];

pub fn is_listed_folder(name: &str) -> bool {
    !name.starts_with('.')
        && name.rsplit_once('.').is_none_or(|(_, ext)| !PACKAGE_EXTENSIONS.iter().any(|package| ext.eq_ignore_ascii_case(package)))
}

pub fn validate_stack_path(path: &str) -> Result<String, NameError> {
    path.split('/')
        .map(|segment| validate_stack_name(segment, &[], None).and_then(|clean| if clean == segment { Ok(clean) } else { Err(NameError::InvalidCharacters) }))
        .collect::<Result<Vec<_>, _>>()
        .map(|segments| segments.join("/"))
}

pub fn stack_parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(parent, _)| parent)
}

pub fn stack_leaf(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, leaf)| leaf)
}

pub fn stack_join(parent: Option<&str>, name: &str) -> String {
    parent.filter(|parent| !parent.is_empty()).map_or_else(|| name.to_owned(), |parent| format!("{parent}/{name}"))
}

pub fn stack_within(path: &str, ancestor: &str) -> bool {
    path.strip_prefix(ancestor).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn stack_rebase(path: &str, from: &str, to: &str) -> Option<String> {
    stack_within(path, from).then(|| format!("{to}{}", &path[from.len()..]))
}

pub fn sanitize_name(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim_matches(['.', ' ']);
    let stripped = trimmed.strip_suffix(".capy").or_else(|| trimmed.strip_suffix(".CAPY")).unwrap_or(trimmed);
    let mut cleaned = String::with_capacity(stripped.len());
    let mut prev_space = false;
    for ch in stripped.chars() {
        let out = if is_forbidden_char(ch) { ' ' } else { ch };
        if out.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(out);
            prev_space = false;
        }
    }
    let cleaned = cleaned.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let candidate = if cleaned.is_empty() || is_reserved_windows_name(cleaned) {
        fallback
    } else {
        cleaned
    };
    truncate_utf8(candidate, MAX_NAME_BYTES).trim_end_matches(['.', ' ']).to_owned()
}

pub fn unique_name(base: &str, existing: &[&str]) -> String {
    let base = truncate_utf8(base.trim_end_matches(['.', ' ']), MAX_NAME_BYTES);
    let taken = |candidate: &str| existing.iter().any(|other| names_collide(other, candidate));
    if !base.is_empty() && !taken(base) {
        return base.to_owned();
    }
    for number in 2u32.. {
        let suffix = format!(" {number}");
        let stem = truncate_utf8(base, MAX_NAME_BYTES.saturating_sub(suffix.len())).trim_end_matches(['.', ' ']);
        let candidate = format!("{stem}{suffix}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

pub fn next_untitled_number(existing: &[&str], localization: &Localizer) -> u64 {
    let taken = |candidate: &str| existing.iter().any(|other| names_collide(other, candidate));
    for number in 1u64.. {
        let mut args = FluentArgs::new();
        args.set("number", number);
        let candidate = localization.format(MessageId::DOCUMENTS_UNTITLED_NUMBERED, &args);
        if !taken(&candidate) {
            return number;
        }
    }
    unreachable!()
}

pub fn next_untitled_name(existing: &[&str], localization: &Localizer) -> String {
    let number = next_untitled_number(existing, localization);
    let mut args = FluentArgs::new();
    args.set("number", number);
    localization.format(MessageId::DOCUMENTS_UNTITLED_NUMBERED, &args)
}

pub fn conflict_copy_name(base: &str, device: &str, existing: &[&str]) -> String {
    let device = sanitize_name(device, "Copy");
    let suffix = format!(" ({device})");
    let stem = truncate_utf8(base.trim_end_matches(['.', ' ']), MAX_NAME_BYTES.saturating_sub(suffix.len()))
        .trim_end_matches(['.', ' ']);
    let combined = format!("{stem}{suffix}");
    unique_name(&combined, existing)
}

pub fn default_stack_name(existing: &[&str], localization: &Localizer) -> String {
    let base = localization.text(MessageId::GALLERY_STACK_DEFAULT_NAME);
    unique_name(&base, existing)
}

pub(crate) fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
