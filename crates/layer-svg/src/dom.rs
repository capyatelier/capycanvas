use crate::limits::{
    SvgImportError, SvgImportLimits, check_cancelled, is_external_reference, preflight_xml_text,
};
use crate::style::{
    ComputedStyle, FontFaceRule, INKSCAPE_NS, LengthAxis, PENPOT_NS, SODIPODI_NS, SVG_NS, StyleTexts, Stylesheet,
    UnitContext, Visibility, XLINK_NS, affine_scale, affine_translate, parse_transform_attr,
    transform_origin, turned_around,
};
use layer_core::authored::Affine64;
use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Svg,
    Group,
    Switch,
    Link,
    Path,
    Rect,
    Circle,
    Ellipse,
    Line,
    Polyline,
    Polygon,
    Image,
    Text,
    ForeignObject,
    FlowRoot,
}

#[derive(Clone, Debug)]
pub struct ResolvedNode {
    pub xml_id: usize,
    pub tag: String,
    pub kind: NodeKind,
    pub id: Option<String>,
    pub label: Option<String>,
    pub title: Option<String>,
    pub desc: Option<String>,
    pub style: ComputedStyle,
    pub units: UnitContext,
    pub local_transform: Affine64,
    pub world_transform: Affine64,
    pub viewport_clip: Option<(Affine64, ViewRect)>,
    pub attrs: BTreeMap<String, String>,
    pub xlink_href: Option<String>,
    pub from_use: bool,
    pub children: Vec<ResolvedNode>,
}

#[derive(Clone, Debug, Default)]
pub struct DocumentFlags {
    pub outside_pictures: usize,
    pub has_animations: bool,
    pub has_foreign_objects: bool,
}

pub struct ParsedSvg {
    pub width: f64,
    pub height: f64,
    pub canvas_size: [u32; 2],
    pub view_box: Option<ViewRect>,
    pub root_transform: Affine64,
    pub title: Option<String>,
    pub desc: Option<String>,
    pub root_style: ComputedStyle,
    pub root_children: Vec<ResolvedNode>,
    pub font_faces: Vec<FontFaceRule>,
    pub flags: DocumentFlags,
    pub element_count: usize,
    pub use_expansions: usize,
}

pub fn parse_svg_tree(
    bytes: &[u8],
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<ParsedSvg, SvgImportError> {
    let text = preflight_xml_text(bytes, limits, cancelled)?;
    let doc = parse_roxml_doc(&text, limits, cancelled)?;
    let styles = StyleTexts::collect(&doc, limits, cancelled)?;
    let sheet = Stylesheet::parse(&styles, limits, cancelled)?;
    let (id_index, flags) = collect_ids_and_flags(&doc, cancelled)?;
    resolve_document_tree(&doc, &sheet, &id_index, flags, limits, cancelled)
}

pub fn parse_roxml_doc<'a>(
    text: &'a str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<roxmltree::Document<'a>, SvgImportError> {
    check_cancelled(cancelled)?;
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: limits.max_elements,
        ..roxmltree::ParsingOptions::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, opts)
        .map_err(map_roxml_error)?;
    check_cancelled(cancelled)?;
    Ok(doc)
}

pub fn collect_ids_and_flags<'a, 'input>(
    doc: &'a roxmltree::Document<'input>,
    cancelled: &AtomicBool,
) -> Result<(HashMap<&'a str, roxmltree::Node<'a, 'input>>, DocumentFlags), SvgImportError> {
    let mut id_index: HashMap<&'a str, roxmltree::Node<'a, 'input>> = HashMap::new();
    let mut flags = DocumentFlags::default();
    for node in doc.descendants() {
        check_cancelled(cancelled)?;
        if !node.is_element() {
            continue;
        }
        flags.has_animations |=
            matches!(node.tag_name().name(), "animate" | "animateTransform" | "animateMotion" | "animateColor" | "set");
        if let Some(id) = node.attribute("id")
            && !id.is_empty()
        {
            id_index.entry(id).or_insert(node);
        }
    }
    Ok((id_index, flags))
}

pub fn resolve_document_tree<'a, 'input>(
    doc: &'a roxmltree::Document<'input>,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    mut flags: DocumentFlags,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<ParsedSvg, SvgImportError> {
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err(SvgImportError::NotSvg);
    }
    if let Some(ns) = root.tag_name().namespace()
        && ns != SVG_NS
    {
        return Err(SvgImportError::NotSvg);
    }

    let (width, height, view_box, root_transform) = resolve_root_viewport(root, sheet, limits)?;
    let canvas_w = width.ceil().max(1.0);
    let canvas_h = height.ceil().max(1.0);
    if !canvas_w.is_finite()
        || !canvas_h.is_finite()
        || canvas_w > f64::from(limits.max_dimension)
        || canvas_h > f64::from(limits.max_dimension)
    {
        return Err(SvgImportError::UnsupportedDimension {
            width: canvas_w.min(f64::from(u32::MAX)) as u32,
            height: canvas_h.min(f64::from(u32::MAX)) as u32,
        });
    }
    let canvas_size = [canvas_w as u32, canvas_h as u32];
    let root_units = match view_box {
        Some(vb) => UnitContext::root(vb.width, vb.height),
        None => UnitContext::root(width, height),
    };
    let root_style = ComputedStyle::resolve(root, None, sheet, root_units, limits);
    let root_units = UnitContext {
        root_font_size: root_style.font_size,
        font_size: root_style.font_size,
        ..root_units
    };

    let mut ctx = ResolveCtx {
        sheet,
        id_index,
        limits,
        cancelled,
        flags: &mut flags,
        use_stack: Vec::new(),
        element_count: 1,
        use_expansions: 0,
    };

    let (title, desc) = extract_title_desc(root);
    let mut root_children = Vec::new();
    if !root_style.display_none {
        for child in root.children().filter(|c| c.is_element()) {
            ctx.resolve_element(
                child,
                &root_style,
                root_units,
                root_transform,
                0,
                false,
                false,
                &mut root_children,
            )?;
        }
    }

    let element_count = ctx.element_count;
    let use_expansions = ctx.use_expansions;
    Ok(ParsedSvg {
        width,
        height,
        canvas_size,
        view_box,
        root_transform,
        title,
        desc,
        root_style,
        root_children,
        font_faces: sheet.font_faces.clone(),
        flags,
        element_count,
        use_expansions,
    })
}

#[expect(clippy::too_many_arguments, reason = "Subtree resolution passes parent style, units, transform, stylesheet, ID index, limits and cancellation")]
pub fn resolve_subtree_elements<'a, 'input>(
    parent: roxmltree::Node<'a, 'input>,
    parent_style: &ComputedStyle,
    units: UnitContext,
    parent_transform: Affine64,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Vec<ResolvedNode>, SvgImportError> {
    let mut flags = DocumentFlags::default();
    let mut ctx = ResolveCtx {
        sheet,
        id_index,
        limits,
        cancelled,
        flags: &mut flags,
        use_stack: Vec::new(),
        element_count: 0,
        use_expansions: 0,
    };
    let mut out = Vec::new();
    if parent.tag_name().name() == "use" {
        ctx.resolve_element(parent, parent_style, units, parent_transform, 0, false, false, &mut out)?;
    } else {
        for child in parent.children().filter(|c| c.is_element()) {
            ctx.resolve_element(child, parent_style, units, parent_transform, 0, false, false, &mut out)?;
        }
    }
    Ok(out)
}

fn map_roxml_error(err: roxmltree::Error) -> SvgImportError {
    match err {
        roxmltree::Error::NodesLimitReached => SvgImportError::ElementLimitExceeded,
        roxmltree::Error::EntityReferenceLoop(_) => SvgImportError::EntityLimitExceeded,
        other => SvgImportError::InvalidXml(other.to_string()),
    }
}

pub(crate) fn css_or_attr<'a>(
    style: &'a ComputedStyle,
    attr: Option<&'a str>,
    name: &str,
) -> Option<&'a str> {
    style
        .get(name)
        .filter(|v| !v.trim().eq_ignore_ascii_case("auto"))
        .or(attr)
}

pub(crate) fn resolve_root_viewport(
    root: roxmltree::Node<'_, '_>,
    sheet: &Stylesheet<'_>,
    limits: &SvgImportLimits,
) -> Result<(f64, f64, Option<ViewRect>, Affine64), SvgImportError> {
    let view_box = root.attribute("viewBox").and_then(parse_view_box);
    let pre_units = match view_box {
        Some(vb) => UnitContext::root(vb.width, vb.height),
        None => UnitContext::root(300.0, 150.0),
    };
    let root_css = ComputedStyle::resolve(root, None, sheet, pre_units, limits);
    let raw_w = css_or_attr(&root_css, root.attribute("width"), "width");
    let raw_h = css_or_attr(&root_css, root.attribute("height"), "height");

    let abs_w = raw_w.and_then(UnitContext::resolve_absolute_length);
    let abs_h = raw_h.and_then(UnitContext::resolve_absolute_length);

    let (width, height) = match (abs_w, abs_h, view_box) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(vb)) if vb.width > 0.0 => (w, w * vb.height / vb.width),
        (None, Some(h), Some(vb)) if vb.height > 0.0 => (h * vb.width / vb.height, h),
        (None, None, Some(vb)) => {
            let pct_w = raw_w.and_then(parse_percent_ratio).unwrap_or(1.0);
            let pct_h = raw_h.and_then(parse_percent_ratio).unwrap_or(1.0);
            (vb.width * pct_w, vb.height * pct_h)
        }
        (Some(w), None, None) => (w, 150.0),
        (None, Some(h), None) => (300.0, h),
        (None, None, None) => (300.0, 150.0),
        (Some(w), None, Some(_)) => (w, 150.0),
        (None, Some(h), Some(_)) => (300.0, h),
    };

    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err(SvgImportError::UnsupportedDimension { width: 0, height: 0 });
    }
    if width.ceil() > f64::from(limits.max_dimension)
        || height.ceil() > f64::from(limits.max_dimension)
    {
        return Err(SvgImportError::UnsupportedDimension {
            width: width.ceil().min(f64::from(u32::MAX)) as u32,
            height: height.ceil().min(f64::from(u32::MAX)) as u32,
        });
    }

    let par = root
        .attribute("preserveAspectRatio")
        .and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
    let tx = match view_box {
        Some(vb) => viewbox_transform(vb, width, height, par),
        None => Affine64::default(),
    };
    Ok((width, height, view_box, tx))
}

fn parse_percent_ratio(raw: &str) -> Option<f64> {
    let p = raw.trim().strip_suffix('%')?;
    let n: f64 = p.trim().parse().ok()?;
    (n.is_finite() && n > 0.0).then_some(n * 0.01)
}

pub fn parse_view_box(raw: &str) -> Option<ViewRect> {
    let vb = svgtypes::ViewBox::from_str(raw.trim()).ok()?;
    if vb.x.is_finite()
        && vb.y.is_finite()
        && vb.w.is_finite()
        && vb.h.is_finite()
        && vb.w > 0.0
        && vb.h > 0.0
    {
        Some(ViewRect {
            x: vb.x,
            y: vb.y,
            width: vb.w,
            height: vb.h,
        })
    } else {
        None
    }
}

pub fn viewbox_transform(
    vb: ViewRect,
    port_w: f64,
    port_h: f64,
    par: Option<svgtypes::AspectRatio>,
) -> Affine64 {
    if vb.width <= 0.0 || vb.height <= 0.0 || port_w <= 0.0 || port_h <= 0.0 {
        return Affine64::default();
    }
    let aspect = par.unwrap_or(svgtypes::AspectRatio {
        defer: false,
        align: svgtypes::Align::XMidYMid,
        slice: false,
    });
    let sx_raw = port_w / vb.width;
    let sy_raw = port_h / vb.height;
    let (sx, sy) = if aspect.align == svgtypes::Align::None {
        (sx_raw, sy_raw)
    } else if aspect.slice {
        let s = sx_raw.max(sy_raw);
        (s, s)
    } else {
        let s = sx_raw.min(sy_raw);
        (s, s)
    };
    let scaled_w = vb.width * sx;
    let scaled_h = vb.height * sy;
    let dx = match aspect.align {
        svgtypes::Align::None
        | svgtypes::Align::XMinYMin
        | svgtypes::Align::XMinYMid
        | svgtypes::Align::XMinYMax => 0.0,
        svgtypes::Align::XMidYMin | svgtypes::Align::XMidYMid | svgtypes::Align::XMidYMax => {
            (port_w - scaled_w) * 0.5
        }
        svgtypes::Align::XMaxYMin | svgtypes::Align::XMaxYMid | svgtypes::Align::XMaxYMax => {
            port_w - scaled_w
        }
    };
    let dy = match aspect.align {
        svgtypes::Align::None
        | svgtypes::Align::XMinYMin
        | svgtypes::Align::XMidYMin
        | svgtypes::Align::XMaxYMin => 0.0,
        svgtypes::Align::XMinYMid | svgtypes::Align::XMidYMid | svgtypes::Align::XMaxYMid => {
            (port_h - scaled_h) * 0.5
        }
        svgtypes::Align::XMinYMax | svgtypes::Align::XMidYMax | svgtypes::Align::XMaxYMax => {
            port_h - scaled_h
        }
    };
    affine_translate(dx, dy)
        .compose(affine_scale(sx, sy))
        .compose(affine_translate(-vb.x, -vb.y))
}

struct ResolveCtx<'a, 'input> {
    sheet: &'a Stylesheet<'input>,
    id_index: &'a HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    limits: &'a SvgImportLimits,
    cancelled: &'a AtomicBool,
    flags: &'a mut DocumentFlags,
    use_stack: Vec<roxmltree::NodeId>,
    element_count: usize,
    use_expansions: usize,
}

impl<'a, 'input> ResolveCtx<'a, 'input> {
    #[expect(clippy::too_many_arguments, reason = "Recursive SVG node resolution passes style, unit context, accumulated transform, depth, use and switch-chosen flags")]
    fn resolve_element(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        parent_style: &ComputedStyle,
        units: UnitContext,
        parent_transform: Affine64,
        depth: usize,
        from_use: bool,
        skip_conditions: bool,
        out: &mut Vec<ResolvedNode>,
    ) -> Result<(), SvgImportError> {
        check_cancelled(self.cancelled)?;
        if depth >= self.limits.max_depth {
            return Err(SvgImportError::DepthLimitExceeded);
        }
        self.element_count += 1;
        if self.element_count > self.limits.max_elements as usize {
            return Err(SvgImportError::ElementLimitExceeded);
        }

        if let Some(ns) = node.tag_name().namespace()
            && ns != SVG_NS
        {
            return Ok(());
        }

        let tag = node.tag_name().name();
        if is_non_rendered_tag(tag) {
            return Ok(());
        }

        let style = ComputedStyle::resolve(node, Some(parent_style), self.sheet, units, self.limits);
        if style.display_none {
            return Ok(());
        }
        let child_units = units.with_font_size(style.font_size);

        if tag == "use" {
            return self.resolve_use(node, &style, child_units, parent_transform, depth, skip_conditions, out);
        }

        if tag == "switch" {
            return self.resolve_switch(node, &style, child_units, parent_transform, depth, from_use, out);
        }

        if !skip_conditions && !conditional_processing_passes(node, self.limits.language.as_deref()) {
            return Ok(());
        }

        if tag == "foreignObject" {
            self.flags.has_foreign_objects = true;
        }

        let Some(kind) = classify_tag(tag) else {
            return Ok(());
        };

        let local_raw = element_transform(node, &style, child_units);
        let pre_vb_world = parent_transform.compose(local_raw);
        let (extra_tx, inner_units, viewport_clip) = if kind == NodeKind::Svg {
            let (tx, iu, rect) = nested_svg_viewport(node, &style, child_units);
            (tx, iu, rect.map(|r| (pre_vb_world, r)))
        } else {
            (Affine64::default(), child_units, None)
        };
        let local_transform = local_raw.compose(extra_tx);
        let world_transform = pre_vb_world.compose(extra_tx);

        let xlink_href = node
            .attribute("href")
            .or_else(|| node.attribute((XLINK_NS, "href")))
            .map(str::to_owned);
        if kind == NodeKind::Image && xlink_href.as_deref().is_some_and(is_external_reference) {
            self.flags.outside_pictures += 1;
        }

        let mut children = Vec::new();
        if matches!(
            kind,
            NodeKind::Svg | NodeKind::Group | NodeKind::Link | NodeKind::FlowRoot
        ) {
            for child in node.children().filter(|c| c.is_element()) {
                self.resolve_element(
                    child,
                    &style,
                    inner_units,
                    world_transform,
                    depth + 1,
                    from_use,
                    false,
                    &mut children,
                )?;
            }
        }

        if kind == NodeKind::Group && children.is_empty() && style.get("filter").is_none() {
            return Ok(());
        }

        let (title, desc) = extract_title_desc(node);
        let attrs = collect_attrs(node);
        let label = given_label(node);
        let id = node.attribute("id").map(str::to_owned);

        out.push(ResolvedNode {
            xml_id: node.id().get() as usize,
            tag: tag.to_owned(),
            kind,
            id,
            label,
            title,
            desc,
            style,
            units: inner_units,
            local_transform,
            world_transform,
            viewport_clip,
            attrs,
            xlink_href,
            from_use,
            children,
        });
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "Switch resolution forwards style, unit context, accumulated transform, depth and use flag")]
    fn resolve_switch(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        parent_transform: Affine64,
        depth: usize,
        from_use: bool,
        out: &mut Vec<ResolvedNode>,
    ) -> Result<(), SvgImportError> {
        let local_transform = element_transform(node, style, units);
        let world_transform = parent_transform.compose(local_transform);
        let mut children = Vec::new();
        if let Some(chosen) = select_switch_child(node, self.limits.language.as_deref()) {
            self.resolve_element(
                chosen,
                style,
                units,
                world_transform,
                depth + 1,
                from_use,
                true,
                &mut children,
            )?;
        }
        if children.is_empty() {
            return Ok(());
        }
        if local_transform.is_identity()
            && style.opacity >= 0.9999
            && style.get("clip-path").is_none()
            && style.get("mask").is_none()
            && style.get("filter").is_none()
        {
            out.extend(children);
        } else {
            let (title, desc) = extract_title_desc(node);
            out.push(ResolvedNode {
                xml_id: node.id().get() as usize,
                tag: "switch".into(),
                kind: NodeKind::Switch,
                id: node.attribute("id").map(str::to_owned),
                label: given_label(node),
                title,
                desc,
                style: style.clone(),
                units,
                local_transform,
                world_transform,
                viewport_clip: None,
                attrs: collect_attrs(node),
                xlink_href: None,
                from_use,
                children,
            });
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "Use resolution forwards style, unit context, accumulated transform, depth and switch-chosen flag")]
    fn resolve_use(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        style: &ComputedStyle,
        units: UnitContext,
        parent_transform: Affine64,
        depth: usize,
        skip_conditions: bool,
        out: &mut Vec<ResolvedNode>,
    ) -> Result<(), SvgImportError> {
        if !skip_conditions && !conditional_processing_passes(node, self.limits.language.as_deref()) {
            return Ok(());
        }
        let Some(href) = node
            .attribute("href")
            .or_else(|| node.attribute((XLINK_NS, "href")))
        else {
            return Ok(());
        };
        let href = href.trim();
        if is_external_reference(href) {
            self.flags.outside_pictures += 1;
            return Ok(());
        }
        let Some(target_id) = href.strip_prefix('#') else {
            return Ok(());
        };
        let Some(&target) = self.id_index.get(target_id) else {
            return Ok(());
        };
        if self.use_stack.contains(&target.id()) {
            return Ok(());
        }
        if self.use_stack.len() >= self.limits.max_use_depth {
            return Err(SvgImportError::UseLimitExceeded);
        }
        self.use_expansions += 1;
        if self.use_expansions > self.limits.max_use_expansions {
            return Err(SvgImportError::UseLimitExceeded);
        }

        let x = node
            .attribute("x")
            .and_then(|v| units.resolve_length(v, LengthAxis::X))
            .unwrap_or(0.0);
        let y = node
            .attribute("y")
            .and_then(|v| units.resolve_length(v, LengthAxis::Y))
            .unwrap_or(0.0);
        let use_tx = element_transform(node, style, units).compose(affine_translate(x, y));
        let world_transform = parent_transform.compose(use_tx);

        self.use_stack.push(target.id());
        let mut children = Vec::new();
        let target_tag = target.tag_name().name();
        let mut viewport_clip = None;
        let mut extra_tx = Affine64::default();

        if target_tag == "symbol" || target_tag == "svg" {
            let sym_style =
                ComputedStyle::resolve(target, Some(style), self.sheet, units, self.limits);
            if !sym_style.display_none
                && let Some((port_w, port_h, inner_units, fit)) = symbol_viewport(node, target, style, &sym_style, units)
            {
                extra_tx = fit;
                let overflow_visible = sym_style
                    .get("overflow")
                    .is_some_and(|v| v.eq_ignore_ascii_case("visible") || v.eq_ignore_ascii_case("auto"));
                if !overflow_visible {
                    viewport_clip = Some((
                        world_transform,
                        ViewRect {
                            x: 0.0,
                            y: 0.0,
                            width: port_w,
                            height: port_h,
                        },
                    ));
                }
                let sym_world = world_transform.compose(extra_tx);
                for child in target.children().filter(|c| c.is_element()) {
                    self.resolve_element(
                        child,
                        &sym_style,
                        inner_units,
                        sym_world,
                        depth + 1,
                        true,
                        false,
                        &mut children,
                    )?;
                }
            }
        } else {
            self.resolve_element(
                target,
                style,
                units,
                world_transform,
                depth + 1,
                true,
                false,
                &mut children,
            )?;
        }
        self.use_stack.pop();

        if children.is_empty() {
            return Ok(());
        }

        let (title, desc) = extract_title_desc(node);
        out.push(ResolvedNode {
            xml_id: node.id().get() as usize,
            tag: "use".into(),
            kind: NodeKind::Group,
            id: node.attribute("id").map(str::to_owned),
            label: given_label(node),
            title,
            desc,
            style: style.clone(),
            units,
            local_transform: use_tx.compose(extra_tx),
            world_transform: world_transform.compose(extra_tx),
            viewport_clip,
            attrs: collect_attrs(node),
            xlink_href: Some(href.to_owned()),
            from_use: true,
            children,
        });
        Ok(())
    }
}

pub(crate) fn symbol_viewport(
    node: roxmltree::Node<'_, '_>,
    target: roxmltree::Node<'_, '_>,
    style: &ComputedStyle,
    target_style: &ComputedStyle,
    units: UnitContext,
) -> Option<(f64, f64, UnitContext, Affine64)> {
    let units = units.with_font_size(target_style.font_size);
    let side = |name: &str, axis: LengthAxis| {
        css_or_attr(style, node.attribute(name), name)
            .or_else(|| css_or_attr(target_style, target.attribute(name), name))
            .and_then(|v| units.resolve_length(v, axis))
            .unwrap_or(units.percent_base(axis))
    };
    let (port_w, port_h) = (side("width", LengthAxis::X), side("height", LengthAxis::Y));
    if port_w <= 0.0 || port_h <= 0.0 {
        return None;
    }
    let Some(view) = target.attribute("viewBox").and_then(parse_view_box) else {
        return Some((port_w, port_h, UnitContext { viewport_w: port_w, viewport_h: port_h, ..units }, Affine64::default()));
    };
    let par = target
        .attribute("preserveAspectRatio")
        .and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
    let inner_units = UnitContext { viewport_w: view.width, viewport_h: view.height, ..units };
    Some((port_w, port_h, inner_units, viewbox_transform(view, port_w, port_h, par)))
}

pub(crate) fn nested_svg_viewport(
    node: roxmltree::Node<'_, '_>,
    style: &ComputedStyle,
    units: UnitContext,
) -> (Affine64, UnitContext, Option<ViewRect>) {
    let x = css_or_attr(style, node.attribute("x"), "x")
        .and_then(|v| units.resolve_length(v, LengthAxis::X))
        .unwrap_or(0.0);
    let y = css_or_attr(style, node.attribute("y"), "y")
        .and_then(|v| units.resolve_length(v, LengthAxis::Y))
        .unwrap_or(0.0);
    let port_w = css_or_attr(style, node.attribute("width"), "width")
        .and_then(|v| units.resolve_length(v, LengthAxis::X))
        .unwrap_or(units.viewport_w);
    let port_h = css_or_attr(style, node.attribute("height"), "height")
        .and_then(|v| units.resolve_length(v, LengthAxis::Y))
        .unwrap_or(units.viewport_h);
    let vb = node.attribute("viewBox").and_then(parse_view_box);
    let par = node
        .attribute("preserveAspectRatio")
        .and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
    let vb_tx = match vb {
        Some(v) if port_w > 0.0 && port_h > 0.0 => viewbox_transform(v, port_w, port_h, par),
        _ => Affine64::default(),
    };
    let inner_units = match vb {
        Some(v) => UnitContext {
            viewport_w: v.width,
            viewport_h: v.height,
            ..units
        },
        None => UnitContext {
            viewport_w: port_w.max(0.0),
            viewport_h: port_h.max(0.0),
            ..units
        },
    };
    let overflow_visible = style
        .get("overflow")
        .is_some_and(|v| v.eq_ignore_ascii_case("visible"));
    let clip = (!overflow_visible && port_w > 0.0 && port_h > 0.0).then_some(ViewRect {
        x,
        y,
        width: port_w,
        height: port_h,
    });
    (affine_translate(x, y).compose(vb_tx), inner_units, clip)
}

fn element_transform(
    node: roxmltree::Node<'_, '_>,
    style: &ComputedStyle,
    units: UnitContext,
) -> Affine64 {
    let raw = style.get("transform").or_else(|| node.attribute("transform"));
    let Some(raw) = raw else {
        return Affine64::default();
    };
    let tx = parse_transform_attr(raw, units).unwrap_or_default();
    turned_around(tx, transform_origin(style.get("transform-origin"), units))
}

pub(crate) fn is_non_rendered_tag(tag: &str) -> bool {
    matches!(
        tag,
        "defs"
            | "title"
            | "desc"
            | "metadata"
            | "style"
            | "script"
            | "symbol"
            | "linearGradient"
            | "radialGradient"
            | "meshgradient"
            | "pattern"
            | "clipPath"
            | "mask"
            | "filter"
            | "marker"
            | "font"
            | "animate"
            | "animateTransform"
            | "animateMotion"
            | "animateColor"
            | "set"
            | "namedview"
    )
}

pub(crate) fn classify_tag(tag: &str) -> Option<NodeKind> {
    Some(match tag {
        "svg" => NodeKind::Svg,
        "g" => NodeKind::Group,
        "a" => NodeKind::Link,
        "path" => NodeKind::Path,
        "rect" => NodeKind::Rect,
        "circle" => NodeKind::Circle,
        "ellipse" => NodeKind::Ellipse,
        "line" => NodeKind::Line,
        "polyline" => NodeKind::Polyline,
        "polygon" => NodeKind::Polygon,
        "image" => NodeKind::Image,
        "text" => NodeKind::Text,
        "foreignObject" => NodeKind::ForeignObject,
        "flowRoot" => NodeKind::FlowRoot,
        _ => return None,
    })
}

fn normalize_lang_tag(raw: &str) -> String {
    raw.trim().replace('_', "-").to_ascii_lowercase()
}

fn language_matches(preferred: &str, candidate: &str) -> bool {
    let pref = normalize_lang_tag(preferred);
    let cand = normalize_lang_tag(candidate);
    if pref.is_empty() || cand.is_empty() {
        return false;
    }
    pref == cand
        || (pref.len() > cand.len() && pref.starts_with(&cand) && pref.as_bytes()[cand.len()] == b'-')
        || (cand.len() > pref.len() && cand.starts_with(&pref) && cand.as_bytes()[pref.len()] == b'-')
}

fn feature_conditions_pass(node: roxmltree::Node<'_, '_>) -> bool {
    if let Some(ext) = node.attribute("requiredExtensions")
        && !ext.trim().is_empty()
    {
        return false;
    }
    if let Some(feats) = node.attribute("requiredFeatures") {
        for feat in feats.split_whitespace() {
            if !is_supported_svg_feature(feat) {
                return false;
            }
        }
    }
    true
}

fn system_language_matches(node: roxmltree::Node<'_, '_>, target: &str) -> bool {
    let Some(langs) = node.attribute("systemLanguage") else {
        return false;
    };
    langs
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|tag| language_matches(target, tag))
}

pub fn select_switch_child<'a, 'input>(
    switch_node: roxmltree::Node<'a, 'input>,
    preferred_lang: Option<&str>,
) -> Option<roxmltree::Node<'a, 'input>> {
    let candidates: Vec<roxmltree::Node<'a, 'input>> = switch_node
        .children()
        .filter(|c| {
            c.is_element()
                && !is_non_rendered_tag(c.tag_name().name())
                && feature_conditions_pass(*c)
        })
        .collect();
    if let Some(pref) = preferred_lang.map(str::trim).filter(|s| !s.is_empty())
        && let Some(&found) = candidates.iter().find(|&&c| system_language_matches(c, pref))
    {
        return Some(found);
    }
    if let Some(&found) = candidates.iter().find(|&&c| system_language_matches(c, "en")) {
        return Some(found);
    }
    candidates
        .iter()
        .rev()
        .copied()
        .find(|&c| c.attribute("systemLanguage").is_none())
}

pub fn conditional_processing_passes(
    node: roxmltree::Node<'_, '_>,
    preferred_lang: Option<&str>,
) -> bool {
    if !feature_conditions_pass(node) {
        return false;
    }
    if let Some(langs) = node.attribute("systemLanguage") {
        let list: Vec<&str> = langs
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if list.is_empty() {
            return false;
        }
        let target = preferred_lang
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("en");
        if !list.iter().any(|l| language_matches(target, l)) {
            return false;
        }
    }
    true
}

fn is_supported_svg_feature(uri: &str) -> bool {
    const PREFIX: &str = "http://www.w3.org/TR/SVG11/feature#";
    let Some(name) = uri.strip_prefix(PREFIX) else {
        return false;
    };
    matches!(
        name,
        "SVG"
            | "SVG-static"
            | "CoreAttribute"
            | "Structure"
            | "BasicStructure"
            | "ConditionalProcessing"
            | "Image"
            | "Style"
            | "ViewportAttribute"
            | "Shape"
            | "Text"
            | "BasicText"
            | "PaintAttribute"
            | "BasicPaintAttribute"
            | "OpacityAttribute"
            | "GraphicsAttribute"
            | "BasicGraphicsAttribute"
            | "Marker"
            | "ColorProfile"
            | "Gradient"
            | "Pattern"
            | "Clip"
            | "Mask"
            | "Filter"
            | "BasicFilter"
            | "XlinkAttribute"
    )
}

fn given_label(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let of_penpot = || node.children().find(|child| child.has_tag_name((PENPOT_NS, "shape")))?.attribute((PENPOT_NS, "name"));
    node.attribute((INKSCAPE_NS, "label")).or_else(of_penpot).map(str::to_owned)
}

fn holds_uuid(id: &str) -> bool {
    id.as_bytes().windows(36).any(|part| {
        part.iter().enumerate().all(|(at, byte)| if matches!(at, 8 | 13 | 18 | 23) { *byte == b'-' } else { byte.is_ascii_hexdigit() })
    })
}

fn extract_title_desc(node: roxmltree::Node<'_, '_>) -> (Option<String>, Option<String>) {
    let mut title = None;
    let mut desc = None;
    for child in node.children().filter(|c| c.is_element()) {
        if child.tag_name().namespace().is_some_and(|ns| ns != SVG_NS) {
            continue;
        }
        match child.tag_name().name() {
            "title" if title.is_none() => {
                let t = collect_text(child);
                if !t.is_empty() {
                    title = Some(t);
                }
            }
            "desc" if desc.is_none() => {
                let d = collect_text(child);
                if !d.is_empty() {
                    desc = Some(d);
                }
            }
            _ => {}
        }
    }
    (title, desc)
}

fn collect_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for desc in node.descendants() {
        if desc.is_text()
            && let Some(t) = desc.text()
        {
            out.push_str(t);
        }
    }
    out.trim().to_owned()
}

fn collect_attrs(node: roxmltree::Node<'_, '_>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for attr in node.attributes() {
        let key = match attr.namespace() {
            None => attr.name().to_owned(),
            Some(ns) if ns == SODIPODI_NS => format!("sodipodi:{}", attr.name()),
            Some(ns) if ns == INKSCAPE_NS => format!("inkscape:{}", attr.name()),
            _ => continue,
        };
        map.insert(key, attr.value().to_owned());
    }
    map
}

impl ResolvedNode {
    pub(crate) fn alone(node: roxmltree::Node<'_, '_>, kind: NodeKind, style: &ComputedStyle, units: UnitContext) -> Self {
        Self {
            xml_id: node.id().get() as usize,
            tag: node.tag_name().name().to_owned(),
            kind,
            id: node.attribute("id").map(str::to_owned),
            label: None,
            title: None,
            desc: None,
            style: style.clone(),
            units,
            local_transform: Affine64::default(),
            world_transform: Affine64::default(),
            viewport_clip: None,
            attrs: collect_attrs(node),
            xlink_href: None,
            from_use: false,
            children: Vec::new(),
        }
    }

    pub fn length_attr(&self, name: &str, axis: LengthAxis) -> Option<f64> {
        css_or_attr(&self.style, self.attrs.get(name).map(String::as_str), name)
            .and_then(|v| self.units.resolve_length(v, axis))
    }

    pub fn is_visible(&self) -> bool {
        self.style.visibility == Visibility::Visible
    }

    pub fn display_name(&self) -> Option<&str> {
        self.label
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.title.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| self.id.as_deref().filter(|s| !s.is_empty() && !holds_uuid(s)))
    }

    pub fn is_kept_together(&self) -> bool {
        self.display_name().is_some() || self.id.as_deref().is_some_and(|id| !id.is_empty())
    }
}
