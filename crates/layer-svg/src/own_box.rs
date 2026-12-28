use crate::dom::{
    ResolvedNode, classify_tag, collect_ids_and_flags, css_or_attr, is_non_rendered_tag, nested_svg_viewport, parse_roxml_doc,
    resolve_root_viewport, select_switch_child, symbol_viewport,
};
use crate::geometry::{build_shape_geometry, object_box, united};
use crate::limits::{SvgImportError, SvgImportLimits, check_cancelled, preflight_xml_text};
use crate::raster::{href_target, image_node_rect, inherited_css_string};
use crate::style::{
    ComputedStyle, LengthAxis, StyleTexts, Stylesheet, UnitContext, affine_translate, parse_transform_attr, transform_origin, turned_around,
};
use crate::text::{fonts::EmbeddedFonts, text_box};
use layer_core::authored::Affine64;
use layer_text::FontSource;
use roxmltree::{Node, NodeId};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

pub fn read_svg_text<'a>(
    bytes: &'a [u8],
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Cow<'a, str>, SvgImportError> {
    let text = preflight_xml_text(bytes, limits, cancelled)?;
    if !text.contains("transform-box") {
        return Ok(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, origin) in fixed_origins(&text, caller_fonts, limits, cancelled)? {
        out.push_str(&text[from..at]);
        out.push_str(&origin);
        from = at;
    }
    out.push_str(&text[from..]);
    Ok(Cow::Owned(out))
}

fn fixed_origins(
    raw_xml: &str,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<BTreeMap<usize, String>, SvgImportError> {
    let doc = match parse_roxml_doc(raw_xml, limits, cancelled) {
        Ok(doc) => doc,
        Err(SvgImportError::InvalidXml(_)) => return Ok(BTreeMap::new()),
        Err(err) => return Err(err),
    };
    let styles = StyleTexts::collect(&doc, limits, cancelled)?;
    let sheet = Stylesheet::parse(&styles, limits, cancelled)?;
    let (id_index, _) = collect_ids_and_flags(&doc, cancelled)?;
    let embedded_fonts = EmbeddedFonts::from_rules(&sheet.font_faces, limits, cancelled);
    let root = doc.root_element();
    let (width, height, view_box, _) = resolve_root_viewport(root, &sheet, limits)?;
    let units = view_box.map_or(UnitContext::root(width, height), |view| UnitContext::root(view.width, view.height));
    let style = ComputedStyle::resolve(root, None, &sheet, units, limits);
    let units = UnitContext { root_font_size: style.font_size, font_size: style.font_size, ..units };
    let mut boxes = OwnBoxes {
        raw_xml,
        sheet: &sheet,
        id_index: &id_index,
        embedded_fonts: &embedded_fonts,
        caller_fonts,
        limits,
        cancelled,
        open_uses: HashSet::new(),
        target_boxes: HashMap::new(),
        visited: 0,
        origins: BTreeMap::new(),
    };
    boxes.around_children(root, &style, units, false, 0)?;
    Ok(boxes.origins)
}

struct OwnBoxes<'r, 'a, 'input> {
    raw_xml: &'r str,
    sheet: &'r Stylesheet<'input>,
    id_index: &'r HashMap<&'a str, Node<'a, 'input>>,
    embedded_fonts: &'r EmbeddedFonts,
    caller_fonts: Option<&'r dyn FontSource>,
    limits: &'r SvgImportLimits,
    cancelled: &'r AtomicBool,
    open_uses: HashSet<NodeId>,
    target_boxes: HashMap<(NodeId, String), Option<[f64; 4]>>,
    visited: u32,
    origins: BTreeMap<usize, String>,
}

impl<'a, 'input> OwnBoxes<'_, 'a, 'input> {
    fn around(
        &mut self,
        node: Node<'a, 'input>,
        parent_style: &ComputedStyle,
        units: UnitContext,
        wanted: bool,
        depth: usize,
    ) -> Result<Option<[f64; 4]>, SvgImportError> {
        check_cancelled(self.cancelled)?;
        self.visited += 1;
        let style = ComputedStyle::resolve(node, Some(parent_style), self.sheet, units, self.limits);
        if style.display_none || depth > self.limits.max_depth || self.visited > self.limits.max_elements {
            return Ok(None);
        }
        let units = units.with_font_size(style.font_size);
        let transform = style.get("transform").or_else(|| node.attribute("transform"));
        let turns_in_own_box =
            transform.is_some() && style.get("transform-box").is_some_and(|area| matches!(area.trim(), "fill-box" | "content-box"));
        let own_box = self.own_box(node, &style, units, wanted || turns_in_own_box, depth)?;
        let moved = if node.tag_name().name() == "use" {
            let along = |name: &str, axis: LengthAxis| node.attribute(name).and_then(|raw| units.resolve_length(raw, axis)).unwrap_or(0.0);
            affine_translate(along("x", LengthAxis::X), along("y", LengthAxis::Y))
        } else {
            Affine64::default()
        };
        let Some(raw) = transform else {
            return Ok(own_box.map(|area| moved.map_bounds(area)));
        };
        let raw_origin = style.get("transform-origin");
        let origin = if let Some([x0, y0, x1, y1]) = own_box.filter(|_| turns_in_own_box) {
            let [x, y] = transform_origin(raw_origin, UnitContext { viewport_w: x1 - x0, viewport_h: y1 - y0, ..units });
            self.fix_origin(node, [x0 + x, y0 + y]);
            [x0 + x, y0 + y]
        } else {
            transform_origin(raw_origin, units)
        };
        let turned = turned_around(parse_transform_attr(raw, units).unwrap_or_default(), origin).compose(moved);
        Ok(own_box.map(|area| turned.map_bounds(area)))
    }

    fn own_box(
        &mut self,
        node: Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        wanted: bool,
        depth: usize,
    ) -> Result<Option<[f64; 4]>, SvgImportError> {
        let tag = node.tag_name().name();
        match tag {
            "g" | "a" | "switch" => return self.around_children(node, style, units, wanted, depth),
            "svg" => {
                let (place, inner_units, _) = nested_svg_viewport(node, style, units);
                let area = self.around_children(node, style, inner_units, wanted, depth)?;
                return Ok(area.map(|area| place.map_bounds(area)));
            }
            _ if is_non_rendered_tag(tag) => {
                self.around_children(node, style, units, false, depth)?;
                return Ok(None);
            }
            _ if !wanted => return Ok(None),
            "use" => return self.around_target(node, style, units, depth),
            "text" | "flowRoot" => {
                return text_box(
                    node, style, units, self.sheet, self.id_index, self.embedded_fonts, self.caller_fonts, self.limits, self.cancelled,
                );
            }
            _ => {}
        }
        let Some(shape) = classify_tag(tag).map(|kind| ResolvedNode::alone(node, kind, style, units)) else {
            return Ok(None);
        };
        if matches!(tag, "image" | "foreignObject") {
            let (x, y, w, h) = image_node_rect(&shape);
            return Ok(w.zip(h).map(|(w, h)| [x, y, x + w, y + h]));
        }
        Ok(build_shape_geometry(&shape).map(|(geometry, _)| object_box(&geometry)))
    }

    fn around_children(
        &mut self,
        node: Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        wanted: bool,
        depth: usize,
    ) -> Result<Option<[f64; 4]>, SvgImportError> {
        let shown = (node.tag_name().name() == "switch").then(|| select_switch_child(node, self.limits.language.as_deref()));
        let mut all: Option<[f64; 4]> = None;
        for child in node.children().filter(|child| child.is_element() && shown.is_none_or(|shown| shown == Some(*child))) {
            if let Some(area) = self.around(child, style, units, wanted, depth + 1)? {
                all = Some(all.map_or(area, |all| united(all, area)));
            }
        }
        Ok(all)
    }

    fn around_target(
        &mut self,
        node: Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        depth: usize,
    ) -> Result<Option<[f64; 4]>, SvgImportError> {
        let Some(target) = href_target(node, self.id_index) else {
            return Ok(None);
        };
        let sides = ["width", "height"].map(|side| css_or_attr(style, node.attribute(side), side));
        let key = (target.id(), format!("{} {sides:?} {units:?}", inherited_css_string(style)));
        if let Some(&known) = self.target_boxes.get(&key) {
            return Ok(known);
        }
        if !self.open_uses.insert(target.id()) {
            return Ok(None);
        }
        let area = if matches!(target.tag_name().name(), "symbol" | "svg") {
            let target_style = ComputedStyle::resolve(target, Some(style), self.sheet, units, self.limits);
            match symbol_viewport(node, target, style, &target_style, units) {
                Some((_, _, inner_units, fit)) => {
                    let area = self.around_children(target, &target_style, inner_units, true, depth + 1)?;
                    area.map(|area| fit.map_bounds(area))
                }
                None => None,
            }
        } else {
            self.around(target, style, units, true, depth + 1)?
        };
        self.open_uses.remove(&target.id());
        self.target_boxes.insert(key, area);
        Ok(area)
    }

    fn fix_origin(&mut self, node: Node<'a, 'input>, [x, y]: [f64; 2]) {
        if node.range().start < node.document().root_element().range().start {
            return;
        }
        let origin = format!("transform-box:view-box;transform-origin:{x}px {y}px");
        let (at, inserted) = if let Some(style) = node.attribute_node("style") {
            (style.range_value().end, format!(";{origin}"))
        } else {
            let start = node.range().start + 1;
            let name = self.raw_xml[start..].find(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).unwrap_or(0);
            (start + name, format!(" style=\"{origin}\""))
        };
        self.origins.insert(at, inserted);
    }
}
