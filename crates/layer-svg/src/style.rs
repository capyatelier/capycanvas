use crate::limits::{SvgImportError, SvgImportLimits, check_cancelled, is_external_reference};
use crate::raster::push_xml_escaped;
use layer_core::authored::Affine64;
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::atomic::AtomicBool;

pub const SVG_NS: &str = "http://www.w3.org/2000/svg";
pub const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
pub const SODIPODI_NS: &str = "http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd";
pub const INKSCAPE_NS: &str = "http://www.inkscape.org/namespaces/inkscape";
pub const PENPOT_NS: &str = "https://penpot.app/xmlns";

pub const DEFAULT_FONT_SIZE: f64 = 16.0;
const PX_PER_INCH: f64 = 96.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthAxis {
    X,
    Y,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitContext {
    pub viewport_w: f64,
    pub viewport_h: f64,
    pub font_size: f64,
    pub root_font_size: f64,
}

impl UnitContext {
    pub fn root(viewport_w: f64, viewport_h: f64) -> Self {
        Self {
            viewport_w,
            viewport_h,
            font_size: DEFAULT_FONT_SIZE,
            root_font_size: DEFAULT_FONT_SIZE,
        }
    }

    pub fn with_font_size(self, font_size: f64) -> Self {
        Self { font_size, ..self }
    }

    pub fn percent_base(self, axis: LengthAxis) -> f64 {
        match axis {
            LengthAxis::X => self.viewport_w,
            LengthAxis::Y => self.viewport_h,
            LengthAxis::Other => (self.viewport_w.hypot(self.viewport_h)) / std::f64::consts::SQRT_2,
        }
    }

    pub fn resolve_length(self, raw: &str, axis: LengthAxis) -> Option<f64> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(num) = lower.strip_suffix("rem") {
            let v: f64 = num.trim().parse().ok()?;
            return (v.is_finite()).then_some(v * self.root_font_size);
        }
        if let Some(num) = lower.strip_suffix("vw") {
            let v: f64 = num.trim().parse().ok()?;
            return (v.is_finite()).then_some(v * self.viewport_w * 0.01);
        }
        if let Some(num) = lower.strip_suffix("vh") {
            let v: f64 = num.trim().parse().ok()?;
            return (v.is_finite()).then_some(v * self.viewport_h * 0.01);
        }
        if let Some(num) = lower.strip_suffix('q') {
            let v: f64 = num.trim().parse().ok()?;
            return (v.is_finite()).then_some(v * (PX_PER_INCH / 101.6));
        }
        let parsed = svgtypes::Length::from_str(trimmed).ok()?;
        if !parsed.number.is_finite() {
            return None;
        }
        let px = match parsed.unit {
            svgtypes::LengthUnit::None | svgtypes::LengthUnit::Px => parsed.number,
            svgtypes::LengthUnit::Em => parsed.number * self.font_size,
            svgtypes::LengthUnit::Ex => parsed.number * self.font_size * 0.5,
            svgtypes::LengthUnit::In => parsed.number * PX_PER_INCH,
            svgtypes::LengthUnit::Cm => parsed.number * (PX_PER_INCH / 2.54),
            svgtypes::LengthUnit::Mm => parsed.number * (PX_PER_INCH / 25.4),
            svgtypes::LengthUnit::Pt => parsed.number * (PX_PER_INCH / 72.0),
            svgtypes::LengthUnit::Pc => parsed.number * (PX_PER_INCH / 6.0),
            svgtypes::LengthUnit::Percent => parsed.number * 0.01 * self.percent_base(axis),
        };
        px.is_finite().then_some(px)
    }

    pub fn resolve_absolute_length(raw: &str) -> Option<f64> {
        let parsed = svgtypes::Length::from_str(raw.trim()).ok()?;
        if !parsed.number.is_finite() {
            return None;
        }
        let px = match parsed.unit {
            svgtypes::LengthUnit::None | svgtypes::LengthUnit::Px => parsed.number,
            svgtypes::LengthUnit::In => parsed.number * PX_PER_INCH,
            svgtypes::LengthUnit::Cm => parsed.number * (PX_PER_INCH / 2.54),
            svgtypes::LengthUnit::Mm => parsed.number * (PX_PER_INCH / 25.4),
            svgtypes::LengthUnit::Pt => parsed.number * (PX_PER_INCH / 72.0),
            svgtypes::LengthUnit::Pc => parsed.number * (PX_PER_INCH / 6.0),
            svgtypes::LengthUnit::Em | svgtypes::LengthUnit::Ex | svgtypes::LengthUnit::Percent => {
                return None;
            }
        };
        px.is_finite().then_some(px)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

#[derive(Clone, Debug)]
pub struct FontFaceRule {
    pub family: String,
    pub src: String,
    pub weight: Option<String>,
    pub style: Option<String>,
    pub stretch: Option<String>,
}

#[derive(Clone, Debug)]
struct CssDecl {
    name: String,
    value: String,
    important: bool,
}

enum RuleSelector<'a> {
    Root,
    Elements(simplecss::Selector<'a>),
}

impl<'a> RuleSelector<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        match text.trim() {
            ":root" => Some(Self::Root),
            text => simplecss::Selector::parse(text).map(Self::Elements),
        }
    }

    fn specificity(&self) -> [u8; 3] {
        match self {
            Self::Root => [0, 1, 0],
            Self::Elements(selector) => selector.specificity(),
        }
    }

    fn matches(&self, node: roxmltree::Node<'_, '_>) -> bool {
        match self {
            Self::Root => node == node.document().root_element(),
            Self::Elements(selector) => selector.matches(&XmlElement(node)),
        }
    }
}

struct CssRule<'a> {
    written: &'a str,
    selectors: Vec<RuleSelector<'a>>,
    decls: Vec<CssDecl>,
    order: usize,
}

pub struct Stylesheet<'a> {
    rules: Vec<CssRule<'a>>,
    pub font_faces: Vec<FontFaceRule>,
}

pub struct StyleTexts(Vec<String>);

impl StyleTexts {
    pub fn collect(
        doc: &roxmltree::Document<'_>,
        limits: &SvgImportLimits,
        cancelled: &AtomicBool,
    ) -> Result<Self, SvgImportError> {
        let mut texts = Vec::new();
        let mut total_bytes = 0usize;
        for node in doc.descendants() {
            check_cancelled(cancelled)?;
            if !node.is_element() || node.tag_name().name() != "style" {
                continue;
            }
            if let Some(media) = node.attribute("media") {
                let low = media.trim().to_ascii_lowercase();
                if !low.is_empty() && !low.contains("all") && !low.contains("screen") {
                    continue;
                }
            }
            if let Some(kind) = node.attribute("type") {
                let low = kind.trim().to_ascii_lowercase();
                if !low.is_empty() && low != "text/css" {
                    continue;
                }
            }
            for child in node.children().filter(|c| c.is_text()) {
                let Some(css) = child.text() else { continue };
                total_bytes = total_bytes.saturating_add(css.len());
                if total_bytes > limits.max_css_bytes {
                    return Err(SvgImportError::TooLarge("CSS stylesheet exceeds limit".into()));
                }
                texts.push(without_comments(css));
            }
        }
        Ok(Self(texts))
    }
}

impl<'a> Stylesheet<'a> {
    pub fn parse(
        texts: &'a StyleTexts,
        limits: &SvgImportLimits,
        cancelled: &AtomicBool,
    ) -> Result<Self, SvgImportError> {
        let mut sheet = Self {
            rules: Vec::new(),
            font_faces: Vec::new(),
        };
        let mut order = 0usize;
        for css in &texts.0 {
            sheet.parse_css(css, limits, &mut order, cancelled)?;
        }
        Ok(sheet)
    }

    fn parse_css(
        &mut self,
        css: &'a str,
        limits: &SvgImportLimits,
        order: &mut usize,
        cancelled: &AtomicBool,
    ) -> Result<(), SvgImportError> {
        self.collect_font_faces(css);
        for (written, declarations) in rule_blocks(css) {
            check_cancelled(cancelled)?;
            let selectors: Vec<_> = split_outside_quotes(written, |ch| ch == ',').into_iter().filter_map(RuleSelector::parse).collect();
            let decls: Vec<CssDecl> = parse_css_declarations(declarations)
                .into_iter()
                .map(|(name, value, important)| CssDecl { name, value, important })
                .collect();
            if decls.is_empty() || selectors.is_empty() {
                continue;
            }
            *order += selectors.len();
            if *order > limits.max_css_rules {
                return Err(SvgImportError::TooLarge("CSS rule count exceeds limit".into()));
            }
            self.rules.push(CssRule { written, selectors, decls, order: *order });
        }
        Ok(())
    }

    pub fn xml(&self) -> String {
        let mut css = String::new();
        for rule in &self.rules {
            css.push_str(rule.written);
            css.push('{');
            for decl in rule.decls.iter().filter(|decl| !decl.name.starts_with("--")) {
                css.push_str(&format!("{}:{}{};", decl.name, decl.value, if decl.important { "!important" } else { "" }));
            }
            css.push('}');
        }
        let mut xml = String::from("<style>");
        push_xml_escaped(&mut xml, &css);
        xml.push_str("</style>");
        xml
    }

    fn collect_font_faces(&mut self, css: &str) {
        let lower = css.to_ascii_lowercase();
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find("@font-face") {
            let start = cursor + rel + 10;
            let Some(brace_open) = css[start..].find('{') else {
                break;
            };
            let body_start = start + brace_open + 1;
            let Some(brace_close) = css[body_start..].find('}') else {
                break;
            };
            let body = &css[body_start..body_start + brace_close];
            let mut family = None;
            let mut src = None;
            let mut weight = None;
            let mut style = None;
            let mut stretch = None;
            for (name, val, _) in parse_css_declarations(body) {
                match name.as_str() {
                    "font-family" => family = Some(unquote_css(&val).to_owned()),
                    "src" => src = Some(val),
                    "font-weight" => weight = Some(val),
                    "font-style" => style = Some(val),
                    "font-stretch" => stretch = Some(val),
                    _ => {}
                }
            }
            if let (Some(family), Some(src)) = (family, src)
                && !family.is_empty()
                && !src.is_empty()
                && !extract_url_token(&src).is_some_and(is_external_reference)
            {
                self.font_faces.push(FontFaceRule {
                    family,
                    src,
                    weight,
                    style,
                    stretch,
                });
            }
            cursor = body_start + brace_close + 1;
        }
    }

    pub fn values_with_references(&self, node: roxmltree::Node<'_, '_>) -> impl Iterator<Item = &str> {
        self.rules
            .iter()
            .filter(move |rule| rule.decls.iter().any(|decl| decl.value.contains("url(")) && rule.selectors.iter().any(|selector| selector.matches(node)))
            .flat_map(|rule| rule.decls.iter().map(|decl| decl.value.as_str()))
    }

    fn matching_decls(&self, node: roxmltree::Node<'_, '_>) -> Vec<(u8, [u8; 3], usize, &CssDecl)> {
        let mut out = Vec::new();
        for rule in &self.rules {
            if let Some(specificity) = rule.selectors.iter().filter(|selector| selector.matches(node)).map(RuleSelector::specificity).max() {
                for decl in &rule.decls {
                    let imp = u8::from(decl.important);
                    out.push((imp, specificity, rule.order, decl));
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct XmlElement<'a, 'input>(roxmltree::Node<'a, 'input>);

impl simplecss::Element for XmlElement<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Self)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0
            .prev_siblings()
            .skip(1)
            .find(|n| n.is_element())
            .map(Self)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, local_name: &str, operator: simplecss::AttributeOperator) -> bool {
        self.0
            .attribute(local_name)
            .is_some_and(|val| operator.matches(val))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        match class {
            simplecss::PseudoClass::FirstChild => self.prev_sibling_element().is_none(),
            simplecss::PseudoClass::Link => {
                self.0.tag_name().name() == "a"
                    && (self.0.has_attribute("href")
                        || self.0.has_attribute((XLINK_NS, "href")))
            }
            _ => false,
        }
    }
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, comment)) = rest.split_once("/*") {
        out.push_str(before);
        out.push(' ');
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

fn rule_blocks(mut css: &str) -> Vec<(&str, &str)> {
    let mut blocks = Vec::new();
    while let Some((before, body)) = css.split_once('{') {
        let end = find_matching(body, ['{', '}']).unwrap_or(body.len());
        let selectors = before.rsplit([';', '}']).next().unwrap_or(before).trim();
        if !selectors.starts_with('@') {
            blocks.push((selectors, &body[..end]));
        }
        css = body.get(end + 1..).unwrap_or("");
    }
    blocks
}

fn parse_css_declarations(raw: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut quote: Option<char> = None;
    let mut push_slice = |slice: &str| {
        let trimmed = slice.trim();
        let Some((name, val)) = trimmed.split_once(':') else {
            return;
        };
        let prop = normalize_prop_name(name);
        if prop.is_empty() {
            return;
        }
        let val = val.trim();
        let (clean, important) = if val.len() >= 10
            && val[val.len() - 10..].eq_ignore_ascii_case("!important")
        {
            (val[..val.len() - 10].trim(), true)
        } else if let Some(bang) = val.rfind('!') {
            if val[bang + 1..].trim().eq_ignore_ascii_case("important") {
                (val[..bang].trim(), true)
            } else {
                (val, false)
            }
        } else {
            (val, false)
        };
        if !clean.is_empty() {
            out.push((prop, clean.to_owned(), important));
        }
    };
    for (i, ch) in raw.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            ';' if paren == 0 => {
                push_slice(&raw[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < raw.len() {
        push_slice(&raw[start..]);
    }
    out
}

fn normalize_prop_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("--") {
        trimmed.to_owned()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub fn unquote_css(raw: &str) -> &str {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

pub fn extract_url_token(raw: &str) -> Option<&str> {
    let low = raw.to_ascii_lowercase();
    let idx = low.find("url(")?;
    let rest = &raw[idx + 4..];
    let close = rest.find(')')?;
    Some(unquote_css(rest[..close].trim()))
}

const INHERITED_PROPS: &[&str] = &[
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "color-rendering",
    "cursor",
    "direction",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "font",
    "font-family",
    "font-feature-settings",
    "font-kerning",
    "font-optical-sizing",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-synthesis",
    "font-variant",
    "font-variant-caps",
    "font-variant-ligatures",
    "font-variant-numeric",
    "font-variant-position",
    "font-variation-settings",
    "font-weight",
    "font-width",
    "glyph-orientation-horizontal",
    "glyph-orientation-vertical",
    "hyphens",
    "image-rendering",
    "kerning",
    "letter-spacing",
    "line-break",
    "line-height",
    "marker",
    "marker-end",
    "marker-mid",
    "marker-start",
    "paint-order",
    "shape-rendering",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-align",
    "text-align-last",
    "text-anchor",
    "text-combine-upright",
    "text-emphasis",
    "text-emphasis-position",
    "text-emphasis-style",
    "text-indent",
    "text-orientation",
    "text-rendering",
    "text-transform",
    "text-underline-position",
    "visibility",
    "white-space",
    "white-space-collapse",
    "word-break",
    "word-spacing",
    "writing-mode",
];

const PRESENTATION_ATTRS: &[&str] = &[
    "alignment-baseline",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "font-family",
    "font-feature-settings",
    "font-kerning",
    "font-optical-sizing",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-synthesis",
    "font-variant",
    "font-variant-caps",
    "font-variant-ligatures",
    "font-variant-numeric",
    "font-variant-position",
    "font-variation-settings",
    "font-weight",
    "font-width",
    "glyph-orientation-horizontal",
    "glyph-orientation-vertical",
    "image-rendering",
    "inline-size",
    "kerning",
    "letter-spacing",
    "line-height",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "mask-type",
    "mix-blend-mode",
    "opacity",
    "overflow",
    "paint-order",
    "shape-inside",
    "shape-margin",
    "shape-padding",
    "shape-subtract",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-align",
    "text-align-last",
    "text-anchor",
    "text-combine-upright",
    "text-decoration",
    "text-decoration-line",
    "text-orientation",
    "text-rendering",
    "text-transform",
    "text-underline-position",
    "transform-origin",
    "unicode-bidi",
    "vector-effect",
    "visibility",
    "white-space",
    "word-spacing",
    "writing-mode",
];

pub fn is_inherited_property(name: &str) -> bool {
    name.starts_with("--") || INHERITED_PROPS.binary_search(&name).is_ok()
}

#[derive(Clone, Debug)]
pub struct ComputedStyle {
    pub props: BTreeMap<String, String>,
    pub custom_props: BTreeMap<String, String>,
    pub font_size: f64,
    pub font_weight: f64,
    pub color: [u8; 4],
    pub display_none: bool,
    pub visibility: Visibility,
    pub opacity: f64,
    pub xml_space_preserve: bool,
    pub xml_lang: Option<String>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            props: BTreeMap::new(),
            custom_props: BTreeMap::new(),
            font_size: DEFAULT_FONT_SIZE,
            font_weight: 400.0,
            color: [0, 0, 0, 255],
            display_none: false,
            visibility: Visibility::Visible,
            opacity: 1.0,
            xml_space_preserve: false,
            xml_lang: None,
        }
    }
}

impl ComputedStyle {
    pub fn get(&self, prop: &str) -> Option<&str> {
        self.props.get(prop).map(String::as_str)
    }

    pub fn resolve(
        node: roxmltree::Node<'_, '_>,
        parent: Option<&Self>,
        sheet: &Stylesheet<'_>,
        units: UnitContext,
        limits: &SvgImportLimits,
    ) -> Self {
        let mut custom_props = parent.map_or_else(BTreeMap::new, |p| p.custom_props.clone());
        let mut props = BTreeMap::new();
        if let Some(p) = parent {
            for (k, v) in &p.props {
                if is_inherited_property(k) {
                    props.insert(k.clone(), v.clone());
                }
            }
        }

        let mut candidates: Vec<(u8, u8, [u8; 3], usize, String, String)> = Vec::new();
        let mut push_decl = |origin: u8, imp: u8, spec: [u8; 3], ord: usize, name: String, val: String| {
            if name == "font" {
                expand_font_shorthand(&val, |k, v| {
                    candidates.push((origin, imp, spec, ord, k.to_owned(), v));
                });
            } else if name == "marker" {
                for m in ["marker-start", "marker-mid", "marker-end"] {
                    candidates.push((origin, imp, spec, ord, m.to_owned(), val.clone()));
                }
            } else {
                candidates.push((origin, imp, spec, ord, name, val));
            }
        };

        for attr in node.attributes() {
            if attr.namespace().is_some() {
                continue;
            }
            let name = attr.name();
            if PRESENTATION_ATTRS.binary_search(&name).is_ok() {
                push_decl(0, 0, [0, 0, 0], 0, name.to_owned(), attr.value().trim().to_owned());
            }
        }

        for (imp, spec, ord, decl) in sheet.matching_decls(node) {
            push_decl(1, imp, spec, ord, decl.name.clone(), decl.value.clone());
        }

        if let Some(inline) = node.attribute("style") {
            for (idx, (name, val, important)) in parse_css_declarations(inline).into_iter().enumerate() {
                push_decl(2, u8::from(important), [255, 255, 255], idx, name, val);
            }
        }

        candidates.sort_by_key(|c| (c.1, c.0, c.2, c.3));

        let mut specified: BTreeMap<String, String> = BTreeMap::new();
        for (_, _, _, _, name, val) in candidates {
            if name.starts_with("--") {
                custom_props.insert(name, val);
            } else {
                specified.insert(name, val);
            }
        }

        let mut own_font_size = None;
        let mut own_font_weight = None;
        let mut own_line_height = false;
        for (name, raw_val) in specified {
            let resolved = resolve_css_vars(&raw_val, &custom_props, limits.max_var_depth);
            let trimmed = resolved.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            let is_fs = name == "font-size";
            let is_fw = name == "font-weight";
            let is_lh = name == "line-height";
            match lower.as_str() {
                "inherit" => {
                    if let Some(p_val) = parent.and_then(|p| p.props.get(&name)) {
                        props.insert(name, p_val.clone());
                    } else {
                        props.remove(&name);
                    }
                    if is_fs {
                        own_font_size = Some(None);
                    }
                    if is_fw {
                        own_font_weight = Some(None);
                    }
                }
                "initial" => {
                    props.remove(&name);
                    if is_fs {
                        own_font_size = Some(Some(DEFAULT_FONT_SIZE));
                    }
                    if is_fw {
                        own_font_weight = Some(Some(400.0));
                    }
                }
                "unset" => {
                    if is_inherited_property(&name) {
                        if let Some(p_val) = parent.and_then(|p| p.props.get(&name)) {
                            props.insert(name, p_val.clone());
                        } else {
                            props.remove(&name);
                        }
                    } else {
                        props.remove(&name);
                    }
                    if is_fs {
                        own_font_size = Some(None);
                    }
                    if is_fw {
                        own_font_weight = Some(None);
                    }
                }
                _ => {
                    if is_fs {
                        let parent_fs = parent.map_or(DEFAULT_FONT_SIZE, |p| p.font_size);
                        own_font_size = Some(resolve_font_size(trimmed, parent_fs, units));
                    }
                    if is_fw {
                        let parent_fw = parent.map_or(400.0, |p| p.font_weight);
                        own_font_weight = Some(crate::text::fonts::parse_font_weight(trimmed, parent_fw));
                    }
                    if is_lh {
                        own_line_height = true;
                    }
                    props.insert(name, trimmed.to_owned());
                }
            }
        }

        let parent_fs = parent.map_or(DEFAULT_FONT_SIZE, |p| p.font_size);
        let font_size = match own_font_size {
            Some(Some(fs)) => fs,
            _ => parent_fs,
        };
        if props.contains_key("font-size") {
            props.insert("font-size".to_owned(), format!("{font_size}px"));
        }
        let parent_fw = parent.map_or(400.0, |p| p.font_weight);
        let font_weight = match own_font_weight {
            Some(Some(fw)) => fw,
            _ => parent_fw,
        };
        if props.contains_key("font-weight") {
            props.insert("font-weight".to_owned(), format!("{font_weight}"));
        }
        if own_line_height && let Some(lh) = props.get("line-height").cloned() {
            let low = lh.trim().to_ascii_lowercase();
            let resolved_px = if let Some(pct) = low.strip_suffix('%') {
                pct.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| (v * 0.01 >= 0.05).then_some(v * 0.01 * font_size))
            } else if low.ends_with("em") || low.ends_with("ex") {
                units
                    .with_font_size(font_size)
                    .resolve_length(&lh, LengthAxis::Y)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| (v >= font_size * 0.05).then_some(v))
            } else {
                None
            };
            if let Some(opt_px) = resolved_px {
                match opt_px {
                    Some(px) => {
                        props.insert("line-height".to_owned(), format!("{px}px"));
                    }
                    None => {
                        props.remove("line-height");
                    }
                }
            }
        }

        let parent_color = parent.map_or([0, 0, 0, 255], |p| p.color);
        let color = props
            .get("color")
            .and_then(|v| parse_css_color(v, parent_color))
            .unwrap_or(parent_color);

        let display_none = props
            .get("display")
            .is_some_and(|v| v.eq_ignore_ascii_case("none"));

        let visibility = match props.get("visibility").map(|v| v.to_ascii_lowercase()).as_deref() {
            Some("hidden") => Visibility::Hidden,
            Some("collapse") => Visibility::Collapse,
            Some("visible") => Visibility::Visible,
            _ => parent.map_or(Visibility::Visible, |p| p.visibility),
        };

        let opacity = props
            .get("opacity")
            .and_then(|v| parse_opacity_value(v))
            .unwrap_or(1.0);

        let xml_space_preserve = match node.attribute((XML_NS, "space")) {
            Some("preserve") => true,
            Some("default") => false,
            _ => parent.is_some_and(|p| p.xml_space_preserve),
        };

        let xml_lang = node
            .attribute((XML_NS, "lang"))
            .or_else(|| node.attribute("lang"))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| parent.and_then(|p| p.xml_lang.clone()));

        Self {
            props,
            custom_props,
            font_size,
            font_weight,
            color,
            display_none,
            visibility,
            opacity,
            xml_space_preserve,
            xml_lang,
        }
    }
}

pub(crate) fn resolve_css_vars(raw: &str, custom: &BTreeMap<String, String>, max_depth: usize) -> String {
    if !raw.contains("var(") || max_depth == 0 {
        return raw.to_owned();
    }
    let mut current = raw.to_owned();
    for _ in 0..max_depth {
        let Some(pos) = current.find("var(") else {
            break;
        };
        let rest = &current[pos + 4..];
        let Some(close) = find_matching(rest, ['(', ')']) else {
            break;
        };
        let inner = &rest[..close];
        let (var_name, fallback) = match inner.find(',') {
            Some(comma) => (inner[..comma].trim(), Some(inner[comma + 1..].trim())),
            None => (inner.trim(), None),
        };
        let replacement = custom
            .get(var_name)
            .map(String::as_str)
            .or(fallback)
            .unwrap_or("");
        let mut next = String::with_capacity(current.len());
        next.push_str(&current[..pos]);
        next.push_str(replacement);
        next.push_str(&rest[close + 1..]);
        if next.len() > 65_536 {
            break;
        }
        current = next;
    }
    current
}

pub(crate) fn find_matching(s: &str, [open, close]: [char; 2]) -> Option<usize> {
    let mut depth = 1usize;
    for (i, ch) in s.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

fn expand_font_shorthand(val: &str, mut emit: impl FnMut(&str, String)) {
    let tokens: Vec<&str> = split_outside_quotes(val, |ch| ch.is_ascii_whitespace());
    if tokens.is_empty() {
        return;
    }
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = tokens[idx];
        let low = tok.to_ascii_lowercase();
        if matches!(low.as_str(), "italic" | "oblique") {
            emit("font-style", low);
            idx += 1;
        } else if low == "small-caps" {
            emit("font-variant", low);
            idx += 1;
        } else if matches!(
            low.as_str(),
            "bold" | "bolder" | "lighter" | "100" | "200" | "300" | "400" | "500" | "600" | "700" | "800" | "900"
        ) {
            emit("font-weight", low);
            idx += 1;
        } else if low == "normal" {
            idx += 1;
        } else {
            break;
        }
    }
    if idx < tokens.len() {
        let size_tok = tokens[idx];
        if let Some((sz, lh)) = size_tok.split_once('/') {
            if !sz.is_empty() {
                emit("font-size", sz.to_owned());
            }
            if !lh.is_empty() {
                emit("line-height", lh.to_owned());
            }
        } else {
            emit("font-size", size_tok.to_owned());
        }
        idx += 1;
    }
    if idx < tokens.len() {
        emit("font-family", tokens[idx..].join(" "));
    }
}

fn split_outside_quotes(s: &str, separates: impl Fn(char) -> bool) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut quote: Option<char> = None;
    for (i, ch) in s.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            if start.is_none() {
                start = Some(i);
            }
            quote = Some(ch);
        } else if separates(ch) {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

pub fn resolve_font_size(raw: &str, parent_fs: f64, units: UnitContext) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let low = trimmed.to_ascii_lowercase();
    let kw = match low.as_str() {
        "xx-small" => Some(9.0),
        "x-small" => Some(10.0),
        "small" => Some(13.0),
        "medium" => Some(16.0),
        "large" => Some(18.0),
        "x-large" => Some(24.0),
        "xx-large" => Some(32.0),
        "smaller" => Some(parent_fs / 1.2),
        "larger" => Some(parent_fs * 1.2),
        _ => None,
    };
    if let Some(v) = kw {
        return Some(v);
    }
    if let Some(pct) = low.strip_suffix('%') {
        let n: f64 = pct.trim().parse().ok()?;
        return (n.is_finite() && n >= 0.0).then_some(parent_fs * n * 0.01);
    }
    let ctx = units.with_font_size(parent_fs);
    let px = ctx.resolve_length(trimmed, LengthAxis::Other)?;
    (px.is_finite() && px >= 0.0).then_some(px)
}

pub fn parse_opacity_value(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some(pct) = trimmed.strip_suffix('%') {
        let n: f64 = pct.trim().parse().ok()?;
        return n.is_finite().then_some((n * 0.01).clamp(0.0, 1.0));
    }
    let n: f64 = trimmed.parse().ok()?;
    n.is_finite().then_some(n.clamp(0.0, 1.0))
}

pub fn parse_css_color(raw: &str, current_color: [u8; 4]) -> Option<[u8; 4]> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("currentcolor") {
        return Some(current_color);
    }
    if trimmed.eq_ignore_ascii_case("transparent") {
        return Some([0, 0, 0, 0]);
    }
    if let Ok(c) = svgtypes::Color::from_str(trimmed) {
        return Some([c.red, c.green, c.blue, c.alpha]);
    }
    parse_css_rgba_hsl(trimmed)
}

fn parse_css_rgba_hsl(raw: &str) -> Option<[u8; 4]> {
    let low = raw.to_ascii_lowercase();
    let (fn_name, rest) = low.split_once('(')?;
    let inner = rest.strip_suffix(')')?.trim();
    let fn_name = fn_name.trim();
    let (main, slash_alpha) = match inner.split_once('/') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = main
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    match fn_name {
        "rgb" | "rgba" if parts.len() == 3 || parts.len() == 4 => {
            let chan = |s: &str| -> Option<u8> {
                if let Some(p) = s.strip_suffix('%') {
                    let v: f64 = p.parse().ok()?;
                    Some((v.clamp(0.0, 100.0) * 2.55).round() as u8)
                } else {
                    let v: f64 = s.parse().ok()?;
                    Some(v.clamp(0.0, 255.0).round() as u8)
                }
            };
            let a_str = slash_alpha.or_else(|| parts.get(3).copied());
            let a = a_str.and_then(parse_opacity_value).unwrap_or(1.0);
            Some([chan(parts[0])?, chan(parts[1])?, chan(parts[2])?, (a * 255.0).round() as u8])
        }
        "hsl" | "hsla" if parts.len() == 3 || parts.len() == 4 => {
            let h = parse_angle_degrees(parts[0])?;
            let s = parts[1].strip_suffix('%')?.parse::<f64>().ok()?.clamp(0.0, 100.0) * 0.01;
            let l = parts[2].strip_suffix('%')?.parse::<f64>().ok()?.clamp(0.0, 100.0) * 0.01;
            let a_str = slash_alpha.or_else(|| parts.get(3).copied());
            let a = a_str.and_then(parse_opacity_value).unwrap_or(1.0);
            let [r, g, b] = hsl_to_rgb(h, s, l);
            Some([r, g, b, (a * 255.0).round() as u8])
        }
        _ => None,
    }
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> [u8; 3] {
    let h = ((h_deg % 360.0) + 360.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |v: f64| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    [to_u8(r1), to_u8(g1), to_u8(b1)]
}

pub fn parse_angle_degrees(raw: &str) -> Option<f64> {
    let low = raw.trim().to_ascii_lowercase();
    let deg = if let Some(n) = low.strip_suffix("deg") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = low.strip_suffix("rad") {
        n.trim().parse::<f64>().ok()?.to_degrees()
    } else if let Some(n) = low.strip_suffix("grad") {
        n.trim().parse::<f64>().ok()? * 0.9
    } else if let Some(n) = low.strip_suffix("turn") {
        n.trim().parse::<f64>().ok()? * 360.0
    } else {
        low.parse::<f64>().ok()?
    };
    deg.is_finite().then_some(deg)
}

pub fn affine_translate(tx: f64, ty: f64) -> Affine64 {
    Affine64([1.0, 0.0, 0.0, 1.0, tx, ty])
}

pub fn affine_scale(sx: f64, sy: f64) -> Affine64 {
    Affine64([sx, 0.0, 0.0, sy, 0.0, 0.0])
}

pub fn affine_rotate(deg: f64, cx: f64, cy: f64) -> Affine64 {
    let (sin, cos) = deg.to_radians().sin_cos();
    let rot = Affine64([cos, sin, -sin, cos, 0.0, 0.0]);
    if cx == 0.0 && cy == 0.0 {
        rot
    } else {
        affine_translate(cx, cy)
            .compose(rot)
            .compose(affine_translate(-cx, -cy))
    }
}

pub fn parse_transform_attr(raw: &str, units: UnitContext) -> Option<Affine64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Some(Affine64::default());
    }
    if let Some(m) = parse_svgtypes_transform(trimmed) {
        return Some(m);
    }
    parse_css_transform(trimmed, units)
}

fn parse_svgtypes_transform(raw: &str) -> Option<Affine64> {
    let mut acc = Affine64::default();
    let mut any = false;
    for token in svgtypes::TransformListParser::from(raw) {
        let token = token.ok()?;
        any = true;
        let next = match token {
            svgtypes::TransformListToken::Matrix { a, b, c, d, e, f } => Affine64([a, b, c, d, e, f]),
            svgtypes::TransformListToken::Translate { tx, ty } => affine_translate(tx, ty),
            svgtypes::TransformListToken::Scale { sx, sy } => affine_scale(sx, sy),
            svgtypes::TransformListToken::Rotate { angle } => affine_rotate(angle, 0.0, 0.0),
            svgtypes::TransformListToken::SkewX { angle } => {
                Affine64([1.0, 0.0, angle.to_radians().tan(), 1.0, 0.0, 0.0])
            }
            svgtypes::TransformListToken::SkewY { angle } => {
                Affine64([1.0, angle.to_radians().tan(), 0.0, 1.0, 0.0, 0.0])
            }
        };
        if !next.0.iter().all(|v| v.is_finite()) {
            return None;
        }
        acc = acc.compose(next);
    }
    any.then_some(acc)
}

fn parse_css_transform(raw: &str, units: UnitContext) -> Option<Affine64> {
    let mut acc = Affine64::default();
    let mut rest = raw.trim();
    let mut any = false;
    while !rest.is_empty() {
        let open = rest.find('(')?;
        let name = rest[..open].trim().to_ascii_lowercase();
        let after_open = &rest[open + 1..];
        let close = after_open.find(')')?;
        let args_str = after_open[..close].trim();
        let args: Vec<&str> = args_str
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        let next = match name.as_str() {
            "matrix" if args.len() == 6 => {
                let mut m = [0.0; 6];
                for (i, a) in args.iter().enumerate() {
                    m[i] = a.parse::<f64>().ok()?;
                }
                Affine64(m)
            }
            "translate" if args.len() == 1 || args.len() == 2 => {
                let tx = units.resolve_length(args[0], LengthAxis::X)?;
                let ty = match args.get(1) {
                    Some(a) => units.resolve_length(a, LengthAxis::Y)?,
                    None => 0.0,
                };
                affine_translate(tx, ty)
            }
            "translatex" if args.len() == 1 => {
                affine_translate(units.resolve_length(args[0], LengthAxis::X)?, 0.0)
            }
            "translatey" if args.len() == 1 => {
                affine_translate(0.0, units.resolve_length(args[0], LengthAxis::Y)?)
            }
            "scale" if args.len() == 1 || args.len() == 2 => {
                let sx = parse_scale_factor(args[0])?;
                let sy = match args.get(1) {
                    Some(a) => parse_scale_factor(a)?,
                    None => sx,
                };
                affine_scale(sx, sy)
            }
            "scalex" if args.len() == 1 => affine_scale(parse_scale_factor(args[0])?, 1.0),
            "scaley" if args.len() == 1 => affine_scale(1.0, parse_scale_factor(args[0])?),
            "rotate" if args.len() == 1 || args.len() == 3 => {
                let deg = parse_angle_degrees(args[0])?;
                let (cx, cy) = if args.len() == 3 {
                    (
                        units.resolve_length(args[1], LengthAxis::X)?,
                        units.resolve_length(args[2], LengthAxis::Y)?,
                    )
                } else {
                    (0.0, 0.0)
                };
                affine_rotate(deg, cx, cy)
            }
            "skewx" if args.len() == 1 => {
                let deg = parse_angle_degrees(args[0])?;
                Affine64([1.0, 0.0, deg.to_radians().tan(), 1.0, 0.0, 0.0])
            }
            "skewy" if args.len() == 1 => {
                let deg = parse_angle_degrees(args[0])?;
                Affine64([1.0, deg.to_radians().tan(), 0.0, 1.0, 0.0, 0.0])
            }
            "skew" if args.len() == 1 || args.len() == 2 => {
                let ax = parse_angle_degrees(args[0])?;
                let ay = match args.get(1) {
                    Some(a) => parse_angle_degrees(a)?,
                    None => 0.0,
                };
                Affine64([1.0, ay.to_radians().tan(), ax.to_radians().tan(), 1.0, 0.0, 0.0])
            }
            _ => return None,
        };
        if !next.0.iter().all(|v| v.is_finite()) {
            return None;
        }
        acc = acc.compose(next);
        any = true;
        rest = after_open[close + 1..].trim_start();
    }
    any.then_some(acc)
}

fn parse_scale_factor(raw: &str) -> Option<f64> {
    if let Some(p) = raw.strip_suffix('%') {
        let v: f64 = p.parse().ok()?;
        v.is_finite().then_some(v * 0.01)
    } else {
        let v: f64 = raw.parse().ok()?;
        v.is_finite().then_some(v)
    }
}

pub fn transform_origin(raw: Option<&str>, units: UnitContext) -> [f64; 2] {
    let mut parts = raw.unwrap_or("0 0").split_whitespace();
    let [first, second] = [parts.next().unwrap_or("0"), parts.next().unwrap_or("center")];
    let names = |part: &str, sides: [&str; 2]| sides.iter().any(|side| part.eq_ignore_ascii_case(side));
    let [x, y] = if names(first, ["top", "bottom"]) || names(second, ["left", "right"]) {
        [second, first]
    } else {
        [first, second]
    };
    let along = |part: &str, axis: LengthAxis| match part.to_ascii_lowercase().as_str() {
        "left" | "top" => 0.0,
        "center" => units.percent_base(axis) * 0.5,
        "right" | "bottom" => units.percent_base(axis),
        _ => units.resolve_length(part, axis).unwrap_or(0.0),
    };
    [along(x, LengthAxis::X), along(y, LengthAxis::Y)]
}

pub fn turned_around(transform: Affine64, [x, y]: [f64; 2]) -> Affine64 {
    affine_translate(x, y).compose(transform).compose(affine_translate(-x, -y))
}
