use crate::raster::{apply_replacements, push_escaped_attr};
use resvg::usvg::filter::{Filter, Kind};
use resvg::usvg::{Group, Node, NonZeroRect, Rect, Tree};
use roxmltree::{Document, ParsingOptions};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

const BLUR_REACH_IN_DEVIATIONS: f32 = 4.0;

pub fn with_effects_limited_to(xml: &str, tree: &Tree, canvas: Rect) -> Option<String> {
    let mut needed = HashMap::new();
    collect_needed(tree.root(), Some(canvas), &mut needed);
    let limited: Vec<_> = tree
        .filters()
        .iter()
        .filter_map(|filter| Some((filter, needed_part(filter.rect(), needed.get(filter.id()).copied()??)?)))
        .collect();
    if limited.is_empty() {
        return None;
    }
    let doc = Document::parse_with_options(xml, ParsingOptions { allow_dtd: true, ..ParsingOptions::default() }).ok()?;
    let written: Vec<_> = doc.descendants().filter(|node| node.tag_name().name() == "filter").collect();
    let none_is_a_copy = tree.filters().iter().all(|filter| written.iter().any(|node| node.attribute("id") == Some(filter.id())));
    if !none_is_a_copy || written.iter().any(|node| node.attributes().any(|attr| attr.name() == "href")) {
        return None;
    }
    let mut changes = Vec::new();
    for (filter, part) in limited {
        let users = written.iter().filter(|node| node.attribute("id") == Some(filter.id()));
        for node in users.filter(|node| node.attribute("primitiveUnits") != Some("objectBoundingBox")) {
            let mut own = vec![("filterUnits", "userSpaceOnUse".to_owned())];
            own.extend(sides(part));
            state_attributes(xml, *node, &own, &mut changes);
            for step in node.children().filter(roxmltree::Node::is_element) {
                let missing: Vec<_> = sides(filter.rect()).into_iter().filter(|(name, _)| !step.has_attribute(*name)).collect();
                if missing.len() < 4 {
                    state_attributes(xml, step, &missing, &mut changes);
                }
            }
        }
    }
    Some(apply_replacements(xml, 0, &mut changes))
}

fn sides(area: NonZeroRect) -> [(&'static str, String); 4] {
    [("x", area.x()), ("y", area.y()), ("width", area.width()), ("height", area.height())].map(|(name, value)| (name, value.to_string()))
}

fn state_attributes(xml: &str, node: roxmltree::Node<'_, '_>, values: &[(&str, String)], changes: &mut Vec<(Range<usize>, String)>) {
    let start = node.range().start;
    let after_name = start + xml[start..].find(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>').unwrap_or(0);
    let mut stated = String::new();
    for (name, value) in values {
        push_escaped_attr(&mut stated, name, value);
        changes.extend(node.attribute_node(*name).map(|attr| (attr.range(), String::new())));
    }
    changes.push((after_name..after_name, stated));
}

fn collect_needed(group: &Group, seen: Option<Rect>, out: &mut HashMap<String, Option<Rect>>) {
    let seen = seen.and_then(|seen| source_area(group.filters(), seen.transform(group.transform().invert()?)?));
    for filter in group.filters() {
        let known = out.entry(filter.id().to_owned()).or_insert(seen);
        *known = united(*known, seen);
    }
    for child in group.children() {
        if let Node::Group(inner) = child {
            collect_needed(inner, seen, out);
        }
        child.subroots(|root| collect_needed(root, None, out));
    }
}

fn source_area(filters: &[Arc<Filter>], seen: Rect) -> Option<Rect> {
    let mut reach = [0.0; 2];
    for step in filters.iter().flat_map(|filter| filter.primitives()) {
        let [x, y] = reach_of(step.kind())?;
        reach = [reach[0] + x, reach[1] + y];
    }
    let [x, y] = reach;
    Rect::from_ltrb(seen.left() - x, seen.top() - y, seen.right() + x, seen.bottom() + y)
}

fn reach_of(step: &Kind) -> Option<[f32; 2]> {
    let blurred = |x: f32, y: f32| [x * BLUR_REACH_IN_DEVIATIONS, y * BLUR_REACH_IN_DEVIATIONS];
    Some(match step {
        Kind::GaussianBlur(blur) => blurred(blur.std_dev_x().get(), blur.std_dev_y().get()),
        Kind::DropShadow(shadow) => {
            let [x, y] = blurred(shadow.std_dev_x().get(), shadow.std_dev_y().get());
            [x + shadow.dx().abs(), y + shadow.dy().abs()]
        }
        Kind::Offset(offset) => [offset.dx().abs(), offset.dy().abs()],
        Kind::Morphology(edge) => [edge.radius_x().get(), edge.radius_y().get()],
        Kind::DisplacementMap(map) => [map.scale().abs() / 2.0; 2],
        Kind::ConvolveMatrix(_) | Kind::Tile(_) | Kind::Image(_) => return None,
        Kind::Turbulence(noise) if noise.stitch_tiles() => return None,
        _ => [0.0; 2],
    })
}

fn united(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    let (a, b) = (a?, b?);
    Rect::from_ltrb(a.left().min(b.left()), a.top().min(b.top()), a.right().max(b.right()), a.bottom().max(b.bottom()))
}

fn needed_part(whole: NonZeroRect, needed: Rect) -> Option<NonZeroRect> {
    let part = NonZeroRect::from_ltrb(
        whole.left().max(needed.left().floor()),
        whole.top().max(needed.top().floor()),
        whole.right().min(needed.right().ceil()),
        whole.bottom().min(needed.bottom().ceil()),
    )?;
    (part.width() * part.height() * 2.0 < whole.width() * whole.height()).then_some(part)
}
