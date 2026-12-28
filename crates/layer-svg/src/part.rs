use crate::raster::{apply_replacements, push_escaped_attr, inherited_css_string};
use crate::style::{
    ComputedStyle, Stylesheet, UnitContext, XLINK_NS, find_matching_paren, parse_css_color, resolve_css_vars,
};
use crate::limits::SvgImportLimits;
use crate::text::frame::extract_url_refs;
use layer_core::authored::Affine64;
use roxmltree::{Document, Node, NodeId, ParsingOptions};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct PartSource<'r, 'a, 'input> {
    pub raw_xml: &'input str,
    pub styles_xml: &'r str,
    pub sheet: &'r Stylesheet<'input>,
    pub id_index: &'r HashMap<&'a str, Node<'a, 'input>>,
    pub limits: &'r SvgImportLimits,
}

struct Reference {
    id: String,
    drawn_in_place: bool,
}

pub struct PartDocument {
    pub xml: String,
    pub flat_mesh: bool,
}

pub fn collect_styles_xml(doc: &Document<'_>, raw_xml: &str) -> String {
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "style")
        .filter_map(|node| raw_xml.get(node.range()))
        .collect()
}

impl<'a, 'input> PartSource<'_, 'a, 'input> {
    pub fn document(
        &self,
        part: Node<'a, 'input>,
        canvas_size: [u32; 2],
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
    ) -> Option<PartDocument> {
        let [w, h] = canvas_size;
        let [a, b, c, d, e, f] = parent_transform.0;
        let inherited = inherited_css_string(parent_style);
        let mut namespaces = BTreeMap::from([("xlink", XLINK_NS)]);
        let mut wanted = Vec::new();
        push_url_refs(&inherited, &mut wanted);
        self.collect_references(part, &mut wanted);
        note_namespaces(part, &mut namespaces);
        let mut taken: HashSet<NodeId> = HashSet::from([part.id()]);
        let mut defs = String::new();
        let mut flat_mesh = false;
        while let Some(Reference { id, drawn_in_place }) = wanted.pop() {
            let Some(&target) = self.id_index.get(id.as_str()) else { continue };
            if target.ancestors().any(|node| taken.contains(&node.id())) {
                continue;
            }
            taken.insert(target.id());
            if target.tag_name().name() == "meshgradient" {
                flat_mesh = true;
                defs.push_str("<linearGradient");
                push_escaped_attr(&mut defs, "id", &id);
                defs.push_str("><stop");
                push_escaped_attr(&mut defs, "stop-color", &self.first_color(target));
                defs.push_str("/></linearGradient>");
                continue;
            }
            self.collect_references(target, &mut wanted);
            note_namespaces(target, &mut namespaces);
            defs.push_str("<g");
            if !drawn_in_place {
                push_escaped_attr(&mut defs, "style", &self.inherited_where_it_stands(target));
            }
            defs.push('>');
            defs.push_str(self.raw_xml.get(target.range())?);
            defs.push_str("</g>");
        }
        let before_root = self.raw_xml.get(..part.document().root_element().range().start)?;
        let entities = before_root.find("<!DOCTYPE").map_or("", |at| &before_root[at..]);
        let mut out = format!("{entities}<svg xmlns=\"http://www.w3.org/2000/svg\"");
        for (prefix, uri) in namespaces {
            push_escaped_attr(&mut out, &format!("xmlns:{prefix}"), uri);
        }
        out.push_str(&format!(
            " width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">{}<defs>{defs}</defs><g transform=\"matrix({a},{b},{c},{d},{e},{f})\"",
            self.styles_xml,
        ));
        push_escaped_attr(&mut out, "style", &inherited);
        out.push('>');
        out.push_str(self.raw_xml.get(part.range())?);
        out.push_str("</g></svg>");
        if out.contains("var(") {
            let style = ComputedStyle::resolve(part, Some(parent_style), self.sheet, UnitContext::root(1.0, 1.0), self.limits);
            out = with_variables(&out, &style.custom_props, self.limits)?;
        }
        Some(PartDocument { xml: out, flat_mesh })
    }

    pub fn first_color(&self, paint_server: Node<'a, 'input>) -> String {
        let colors = paint_server.descendants().filter(Node::is_element).filter_map(|node| {
            let style = ComputedStyle::resolve(node, None, self.sheet, UnitContext::root(1.0, 1.0), self.limits);
            style.get("stop-color").or_else(|| style.get("fill")).map(str::to_owned)
        });
        colors.into_iter().find(|color| is_plain_color(color)).unwrap_or_else(|| "#808080".to_owned())
    }

    fn collect_references(&self, root: Node<'a, 'input>, out: &mut Vec<Reference>) {
        for node in root.descendants().filter(Node::is_element) {
            let tag = node.tag_name().name();
            for attr in node.attributes() {
                if attr.name() == "href" && tag != "a" {
                    if let Some(id) = attr.value().trim().strip_prefix('#') {
                        out.push(Reference { id: id.to_owned(), drawn_in_place: tag == "use" });
                    }
                } else {
                    push_url_refs(attr.value(), out);
                }
            }
            for value in self.sheet.values_with_references(node) {
                push_url_refs(value, out);
            }
        }
    }

    fn inherited_where_it_stands(&self, node: Node<'a, 'input>) -> String {
        let mut above: Vec<_> = node.ancestors().skip(1).filter(Node::is_element).collect();
        let mut style = ComputedStyle::default();
        while let Some(parent) = above.pop() {
            style = ComputedStyle::resolve(parent, Some(&style), self.sheet, UnitContext::root(1.0, 1.0), self.limits);
        }
        inherited_css_string(&style)
    }
}

fn with_variables(xml: &str, values: &BTreeMap<String, String>, limits: &SvgImportLimits) -> Option<String> {
    let doc = Document::parse_with_options(xml, ParsingOptions { allow_dtd: true, ..ParsingOptions::default() }).ok()?;
    let mut stated = BTreeMap::new();
    let mut length = xml.len();
    for node in doc.descendants() {
        let rules = (node.is_text() && node.parent_element().is_some_and(|parent| parent.tag_name().name() == "style")).then(|| node.range());
        for place in node.attributes().map(|attr| attr.range_value()).chain(rules) {
            if !xml[place.clone()].contains("var(") || stated.contains_key(&place.start) {
                continue;
            }
            let text = named_values(&xml[place.clone()], values, limits)?;
            length += text.len();
            if length as u64 > limits.max_expanded_bytes {
                return None;
            }
            stated.insert(place.start, (place, text));
        }
    }
    Some(apply_replacements(xml, 0, &mut stated.into_values().collect::<Vec<_>>()))
}

fn named_values(raw: &str, values: &BTreeMap<String, String>, limits: &SvgImportLimits) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find("var(") {
        let Some(length) = find_matching_paren(&rest[at + 4..]) else { break };
        let (name, after) = rest[at..].split_at(length + 5);
        let value = resolve_css_vars(name, values, limits.max_var_depth);
        out.push_str(&rest[..at]);
        out.push_str(if value.contains(['"', '\'', '<', '&']) { name } else { &value });
        if out.len() as u64 > limits.max_expanded_bytes {
            return None;
        }
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

pub fn is_plain_color(value: &str) -> bool {
    parse_css_color(value, [0, 0, 0, 255]).is_some()
}

fn push_url_refs(value: &str, out: &mut Vec<Reference>) {
    if value.contains("url(") {
        out.extend(extract_url_refs(value).into_iter().map(|id| Reference { id, drawn_in_place: false }));
    }
}

fn note_namespaces<'a>(node: Node<'a, '_>, out: &mut BTreeMap<&'a str, &'a str>) {
    for namespace in node.namespaces() {
        if let Some(prefix) = namespace.name().filter(|&prefix| prefix != "xml") {
            out.entry(prefix).or_insert(namespace.uri());
        }
    }
}
