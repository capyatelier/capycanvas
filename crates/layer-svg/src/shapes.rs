use crate::dom::{
    DocumentFlags, NodeKind, ParsedSvg, ResolvedNode, ViewRect, collect_ids_and_flags,
    parse_roxml_doc, parse_view_box, resolve_document_tree, resolve_subtree_elements,
    viewbox_transform,
};
use crate::geometry::{
    MarkerPos, build_shape_geometry, close_geometry_for_clip, dash_geometry,
    extract_marker_vertices, merge_clip_geometries, object_box, parse_dasharray, view_rect_geometry,
};
use crate::limits::{
    SvgImportError, SvgImportLimits, check_cancelled, is_external_reference, read_bounded,
};
use crate::own_box::read_svg_text;
use crate::paint::{
    PaintContext, PaintSlot, RasterPaintReason, ResolvedPaint, parse_blend_mode, parse_clip_rule,
    parse_fill_rule, parse_paint_order, parse_stroke_params, resolve_paint,
};
use crate::part::{PartSource, is_plain_color};
use crate::raster::{
    ImageClipResult, PartLosses, PartPicture, clip_image_object, decode_embedded_image,
    image_node_rect, rasterize_part,
};
use crate::report::{SvgImportOutcome, SvgImportReport};
use crate::style::{
    ComputedStyle, INKSCAPE_NS, LengthAxis, StyleTexts, Stylesheet, UnitContext, affine_rotate, affine_scale,
    affine_translate, extract_url_token, parse_angle_degrees, parse_css_color,
    parse_opacity_value, parse_transform_attr,
};
use crate::text::{
    ImportedTextItem, TextImportAction, fonts::EmbeddedFonts, import_text_node,
    try_import_marked_capy_text_group,
};
use layer_core::authored::text::GroupItem;
use layer_core::authored::vector::{
    Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Slot, Stroke, Style,
    VectorObject,
};
use layer_core::authored::{
    Affine64, Image, ImageInterpolation, ImageObject, ImportNoteRecord, ImportReportKind,
    ImportSubstitutedBlend,
    ImportTextSetting, Occurrence, OccurrenceContent, OccurrenceHandle, PortableId, Resource,
    bounded_name,
};
use layer_core::{Artwork, BlendSpace, Document, LayerBlend, Stack};
use layer_text::FontSource;
use std::collections::HashMap;
use std::io::Read;
use std::str::FromStr;
use std::sync::{Arc, atomic::AtomicBool};
use svgtypes::{FilterValue, FilterValueListParser};

enum LayerDraft {
    Vector {
        name: Arc<str>,
        hidden: bool,
        opacity: f32,
        blend: LayerBlend,
        records: Vec<Record>,
        slots: Vec<Slot>,
        report_notes: Vec<ImportReportKind>,
    },
    Image {
        name: Arc<str>,
        hidden: bool,
        opacity: f32,
        blend: LayerBlend,
        object: ImageObject,
        report_notes: Vec<ImportReportKind>,
    },
}

pub fn import_svg_reader(
    reader: impl Read,
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<SvgImportOutcome, SvgImportError> {
    import_svg_reader_with_fonts(reader, source_name, limits, cancelled, None)
}

pub fn import_svg_reader_with_fonts(
    reader: impl Read,
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    fonts: Option<&dyn FontSource>,
) -> Result<SvgImportOutcome, SvgImportError> {
    let bytes = read_bounded(reader, limits, cancelled)?;
    import_svg_bytes_with_fonts(&bytes, source_name, limits, cancelled, fonts)
}

pub fn import_svg_bytes(
    bytes: &[u8],
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<SvgImportOutcome, SvgImportError> {
    import_svg_bytes_with_fonts(bytes, source_name, limits, cancelled, None)
}

pub fn import_svg_bytes_with_fonts(
    bytes: &[u8],
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    fonts: Option<&dyn FontSource>,
) -> Result<SvgImportOutcome, SvgImportError> {
    let raw_xml = read_svg_text(bytes, fonts, limits, cancelled)?;
    let doc = parse_roxml_doc(&raw_xml, limits, cancelled)?;
    let styles = StyleTexts::collect(&doc, limits, cancelled)?;
    let sheet = Stylesheet::parse(&styles, limits, cancelled)?;
    let (id_index, flags) = collect_ids_and_flags(&doc, cancelled)?;
    let parsed = match resolve_document_tree(&doc, &sheet, &id_index, flags.clone(), limits, cancelled) {
        Ok(parsed) => parsed,
        Err(SvgImportError::UseLimitExceeded) => {
            return import_svg_as_picture(&doc, bytes, &flags, source_name, limits, cancelled, fonts);
        }
        Err(err) => return Err(err),
    };
    match build_document_from_parsed(
        &doc,
        &raw_xml,
        &sheet,
        &id_index,
        &parsed,
        source_name,
        limits,
        cancelled,
        fonts,
    ) {
        Ok(outcome) => Ok(outcome),
        Err(SvgImportError::UseLimitExceeded) => {
            import_svg_as_picture(&doc, bytes, &flags, source_name, limits, cancelled, fonts)
        }
        Err(err) => Err(err),
    }
}

fn init_report(source_name: &str, flags: &DocumentFlags) -> SvgImportReport {
    let mut report = SvgImportReport {
        source_name: source_name.to_owned(),
        ..Default::default()
    };
    if flags.has_animations {
        report.push_document(ImportReportKind::AnimationTimingNotKept);
    }
    if flags.outside_pictures > 0 {
        report.push_document(ImportReportKind::UnrecognizedLayerData {
            key: "External SVG link".into(),
        });
    }
    report
}

fn import_svg_as_picture(
    doc: &roxmltree::Document<'_>,
    bytes: &[u8],
    flags: &DocumentFlags,
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    caller_fonts: Option<&dyn FontSource>,
) -> Result<SvgImportOutcome, SvgImportError> {
    let source = crate::raster::render_svg_source_image(bytes, limits, cancelled, caller_fonts)?;
    let mut report = init_report(source_name, flags);
    let mut notes = vec![ImportReportKind::ShapeAsPixels];
    if doc
        .descendants()
        .any(|n| n.is_element() && matches!(n.tag_name().name(), "text" | "flowRoot"))
    {
        notes.push(ImportReportKind::TextAsPixels);
    }
    let title = doc
        .root_element()
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "title")
        .and_then(|n| n.text())
        .map(str::trim);
    let canvas_size = source.extent;
    let layer = LayerDraft::Image {
        name: default_layer_name(title, source_name),
        hidden: false,
        opacity: 1.0,
        blend: LayerBlend::Normal,
        object: ImageObject {
            image: Image::new(source),
            affine: Affine64::default(),
            interpolation: ImageInterpolation::Linear,
            vector: None,
        },
        report_notes: notes,
    };
    let document = assemble_document(canvas_size, source_name, vec![layer], &mut report)?;
    Ok(SvgImportOutcome { document, report })
}

#[expect(clippy::too_many_arguments, reason = "Document builder threads parsed XML doc, raw text, stylesheet, ID index, resolved tree, source name, limits, cancellation and optional fonts")]
fn build_document_from_parsed<'a, 'input>(
    doc: &'a roxmltree::Document<'input>,
    raw_xml: &'input str,
    sheet: &Stylesheet<'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    parsed: &ParsedSvg,
    source_name: &str,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    caller_fonts: Option<&dyn FontSource>,
) -> Result<SvgImportOutcome, SvgImportError> {
    let mut report = init_report(source_name, &parsed.flags);

    let styles_xml = sheet.xml();
    let embedded_fonts = EmbeddedFonts::from_rules(&parsed.font_faces, limits, cancelled);
    let node_by_xml_id: HashMap<usize, roxmltree::Node<'a, 'input>> = doc
        .descendants()
        .filter(|n| n.is_element())
        .map(|n| (n.id().get() as usize, n))
        .collect();

    let mut builder = ShapeBuilder {
        raw_xml,
        styles_xml: &styles_xml,
        sheet,
        id_index,
        node_by_xml_id: &node_by_xml_id,
        embedded_fonts: &embedded_fonts,
        caller_fonts,
        canvas_size: parsed.canvas_size,
        limits,
        cancelled,
        next_item_id: 1,
        report: &mut report,
        layers: Vec::new(),
        cur_records: Vec::new(),
        cur_slots: Vec::new(),
        cur_notes: Vec::new(),
        group_stack: Vec::new(),
        marker_stack: Vec::new(),
    };

    let split_top_level = should_split_top_level_layers(&parsed.root_children, &node_by_xml_id);
    if split_top_level {
        for child in &parsed.root_children {
            check_cancelled(cancelled)?;
            builder.emit_top_level_layer(child, &parsed.root_style, parsed.root_transform)?;
        }
    } else {
        for child in &parsed.root_children {
            check_cancelled(cancelled)?;
            builder.emit_node(child, &parsed.root_style, parsed.root_transform, &PaintContext::default())?;
        }
        builder.flush_current_vector_layer(
            default_layer_name(parsed.title.as_deref(), source_name),
            false,
            1.0,
            LayerBlend::Normal,
        );
    }

    let layers = builder.layers;
    let document = assemble_document(parsed.canvas_size, source_name, layers, &mut report)?;
    Ok(SvgImportOutcome { document, report })
}

fn should_split_top_level_layers(
    children: &[ResolvedNode],
    node_by_xml_id: &HashMap<usize, roxmltree::Node<'_, '_>>,
) -> bool {
    if children.len() < 2 {
        return false;
    }
    let has_inkscape_layer = children.iter().any(|c| {
        node_by_xml_id
            .get(&c.xml_id)
            .and_then(|n| n.attribute((INKSCAPE_NS, "groupmode")))
            .is_some_and(|v| v.eq_ignore_ascii_case("layer"))
    });
    if has_inkscape_layer {
        return true;
    }
    let named_groups = children
        .iter()
        .filter(|c| c.kind == NodeKind::Group && c.display_name().is_some())
        .count();
    named_groups >= 2 && named_groups * 2 >= children.len()
}

fn default_layer_name(title: Option<&str>, source_name: &str) -> Arc<str> {
    if let Some(title) = title.filter(|s| !s.is_empty()) {
        return bounded_name(title);
    }
    let stem = source_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(source_name);
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
    let clean = bounded_name(stem);
    if clean.is_empty() {
        Arc::from("SVG")
    } else {
        clean
    }
}

struct ShapeBuilder<'a, 'input, 'r> {
    raw_xml: &'input str,
    styles_xml: &'r str,
    sheet: &'r Stylesheet<'input>,
    id_index: &'r HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    node_by_xml_id: &'r HashMap<usize, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &'r EmbeddedFonts,
    caller_fonts: Option<&'r dyn FontSource>,
    canvas_size: [u32; 2],
    limits: &'r SvgImportLimits,
    cancelled: &'r AtomicBool,
    next_item_id: u64,
    report: &'r mut SvgImportReport,
    layers: Vec<LayerDraft>,
    cur_records: Vec<Record>,
    cur_slots: Vec<Slot>,
    cur_notes: Vec<ImportReportKind>,
    group_stack: Vec<GroupItem>,
    marker_stack: Vec<roxmltree::NodeId>,
}

impl<'a, 'input> ShapeBuilder<'a, 'input, '_> {
    fn alloc_id(&mut self) -> ItemId {
        let id = ItemId(self.next_item_id);
        self.next_item_id = self.next_item_id.saturating_add(1);
        id
    }

    fn accumulated_group_opacity(&self) -> f64 {
        self.group_stack
            .iter()
            .fold(1.0, |acc, g| acc * g.opacity)
            .clamp(0.0, 1.0)
    }

    fn reopen_active_groups(&mut self) {
        let templates = self.group_stack.clone();
        for mut g in templates {
            g.id = self.alloc_id();
            self.cur_records.push(Record::Group(g));
        }
    }

    fn flush_current_vector_layer(
        &mut self,
        name: Arc<str>,
        hidden: bool,
        opacity: f32,
        blend: LayerBlend,
    ) {
        for _ in 0..self.group_stack.len() {
            self.cur_records.push(Record::End);
        }
        let records = finalize_layer_records(std::mem::take(&mut self.cur_records));
        let slots = std::mem::take(&mut self.cur_slots);
        let report_notes = std::mem::take(&mut self.cur_notes);
        if !records.is_empty() {
            self.layers.push(LayerDraft::Vector {
                name,
                hidden,
                opacity,
                blend,
                records,
                slots,
                report_notes,
            });
        }
        if !self.group_stack.is_empty() {
            self.reopen_active_groups();
        }
    }

    fn emit_top_level_layer(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
    ) -> Result<(), SvgImportError> {
        let layer_name = node_layer_name(node, "Layer");
        let (blend, sub_blend) = parse_blend_mode(&node.style);
        let opacity = node.style.opacity.clamp(0.0, 1.0) as f32;
        if let Some(orig) = sub_blend {
            self.cur_notes
                .push(ImportReportKind::BlendModeSubstituted { original: orig });
        }
        if node.kind == NodeKind::Group
            && !self.needs_subtree_raster(node, None)?
            && node.style.get("clip-path").is_none()
            && node.style.get("mask").is_none()
            && node.viewport_clip.is_none()
        {
            for child in &node.children {
                self.emit_node(child, &node.style, node.world_transform, &PaintContext::default())?;
            }
            self.flush_current_vector_layer(layer_name, !node.is_visible(), opacity, blend);
            return Ok(());
        }
        self.emit_node(node, parent_style, parent_transform, &PaintContext::default())?;
        self.flush_current_vector_layer(layer_name, false, 1.0, LayerBlend::Normal);
        Ok(())
    }

    fn needs_subtree_raster(
        &self,
        node: &ResolvedNode,
        local_bounds: Option<[f64; 4]>,
    ) -> Result<bool, SvgImportError> {
        if node.kind == NodeKind::ForeignObject {
            return Ok(true);
        }
        if filter_use(&node.style, self.id_index) == FilterUse::Drawable {
            return Ok(true);
        }
        if has_valid_url_ref(node.style.get("mask"), self.id_index, "mask") {
            return Ok(self.try_resolve_plain_mask_as_clips(node, local_bounds)?.is_none());
        }
        Ok(self.clip_path_of(node).is_some_and(clips_to_letters))
    }

    fn clip_path_of(&self, node: &ResolvedNode) -> Option<roxmltree::Node<'a, 'input>> {
        let id = extract_url_token(node.style.get("clip-path")?)?.strip_prefix('#')?;
        self.id_index.get(id).copied().filter(|clip| clip.tag_name().name() == "clipPath")
    }

    fn rasterize_node_as_layer(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        paint_ctx: &PaintContext,
        reason: ImportReportKind,
    ) -> Result<(), SvgImportError> {
        let document = self
            .node_by_xml_id
            .get(&node.xml_id)
            .and_then(|&part| self.part_source().document(part, self.canvas_size, parent_style, parent_transform));
        let flat_mesh = document.as_ref().is_some_and(|document| document.flat_mesh);
        let mut losses = PartLosses::default();
        let picture = match document {
            Some(part) => rasterize_part(self.canvas_size, &part.xml, self.caller_fonts, self.limits, self.cancelled, &mut losses)?,
            None => PartPicture::Failed,
        };
        let drawn = match picture {
            PartPicture::Drawn(drawn) => drawn,
            PartPicture::Blank if !losses.letters && !losses.pictures => return Ok(()),
            PartPicture::Blank | PartPicture::Failed => {
                if losses.letters {
                    let name = node_layer_name(node, "Picture").to_string();
                    self.report.push_layer(LETTERS_WITHOUT_FONT, None, name, !node.is_visible());
                }
                return self.emit_without_effect(node, parent_style, parent_transform, paint_ctx);
            }
        };
        let (Some(object), clip_notes) = self.clipped_by_groups(drawn, Vec::new())? else {
            return Ok(());
        };
        let (blend, sub_blend) = parse_blend_mode(&node.style);
        let mut notes = Vec::new();
        if flat_mesh {
            notes.push(not_imported("SVG mesh gradient"));
        }
        if !flat_mesh || reason != ImportReportKind::PatternFillAsPixels {
            notes.push(reason);
        }
        if node_contains_text(node) && !notes.contains(&ImportReportKind::TextAsPixels) {
            notes.push(ImportReportKind::TextAsPixels);
        }
        notes.extend(sub_blend.map(|original| ImportReportKind::BlendModeSubstituted { original }));
        notes.extend(losses.letters.then_some(LETTERS_WITHOUT_FONT));
        notes.extend(losses.pictures.then(|| not_imported("SVG picture")));
        notes.extend(loses_filter_inside(node, self.id_index).then(|| not_imported("SVG filter")));
        notes.extend(clip_notes);
        self.flush_current_vector_layer(Arc::from("Shapes"), false, 1.0, LayerBlend::Normal);
        self.layers.push(LayerDraft::Image {
            name: node_layer_name(node, "Picture"),
            hidden: !node.is_visible(),
            opacity: self.accumulated_group_opacity() as f32,
            blend,
            object,
            report_notes: notes,
        });
        Ok(())
    }

    fn emit_without_effect(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        paint_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        let mut plain = node.clone();
        let mut lost = Vec::new();
        if filter_use(&node.style, self.id_index) != FilterUse::Absent {
            plain.style.props.remove("filter");
            lost.push(not_imported("SVG filter"));
        }
        if has_valid_url_ref(node.style.get("mask"), self.id_index, "mask") {
            plain.style.props.remove("mask");
            lost.push(not_imported("SVG mask"));
        }
        if self.clip_path_of(node).is_some_and(clips_to_letters) {
            plain.style.props.remove("clip-path");
            lost.push(ImportReportKind::ClippingDropped);
        }
        if lost.is_empty() {
            for paint in ["fill", "stroke"] {
                if let Some((color, key)) = node.style.get(paint).and_then(|raw| self.plain_color_for(raw)) {
                    plain.style.props.insert(paint.to_owned(), color);
                    lost.push(not_imported(key));
                }
            }
        }
        if lost.is_empty() {
            lost.push(match node.kind {
                NodeKind::Text | NodeKind::FlowRoot => ImportReportKind::TextWithoutPixels,
                _ => not_imported("SVG foreignObject"),
            });
        } else {
            let before = self.emitted_ink();
            self.emit_node(&plain, parent_style, parent_transform, paint_ctx)?;
            if before == self.emitted_ink() {
                return Ok(());
            }
        }
        let name = node_layer_name(node, "Picture");
        for note in lost {
            self.report.push_layer(note, None, name.to_string(), !node.is_visible());
        }
        Ok(())
    }

    fn emitted_ink(&self) -> (usize, usize) {
        let records = self.cur_records.iter().filter(|record| !matches!(record, Record::Group(_) | Record::End));
        (self.layers.len(), records.count())
    }

    fn part_source(&self) -> PartSource<'_, 'a, 'input> {
        PartSource {
            raw_xml: self.raw_xml,
            styles_xml: self.styles_xml,
            sheet: self.sheet,
            id_index: self.id_index,
            limits: self.limits,
        }
    }

    fn plain_color_for(&self, raw: &str) -> Option<(String, &'static str)> {
        let &server = self.id_index.get(extract_url_token(raw)?.strip_prefix('#')?)?;
        let key = match server.tag_name().name() {
            "pattern" => "SVG pattern",
            "meshgradient" => "SVG mesh gradient",
            _ => return None,
        };
        let beside = raw.split_once(')').map(|(_, rest)| rest.trim()).filter(|value| is_plain_color(value));
        Some((beside.map_or_else(|| self.part_source().first_color(server), str::to_owned), key))
    }

    fn clipped_by_groups(
        &self,
        picture: ImageObject,
        own_clips: Vec<(PathGeometry, FillRule)>,
    ) -> Result<(Option<ImageObject>, Vec<ImportReportKind>), SvgImportError> {
        let mut clips: Vec<(PathGeometry, FillRule)> = self
            .group_stack
            .iter()
            .filter_map(|group| group.clip.as_deref().cloned())
            .collect();
        clips.extend(own_clips);
        Ok(match clip_image_object(picture, &clips, self.limits)? {
            ImageClipResult::Clipped(picture) => (Some(picture), Vec::new()),
            ImageClipResult::Empty => (None, Vec::new()),
            ImageClipResult::Unclipped(picture) => (Some(picture), vec![ImportReportKind::ClippingDropped]),
        })
    }

    fn emit_node(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        paint_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        check_cancelled(self.cancelled)?;
        let shape_bounds = build_shape_geometry(node).map(|(g, _)| object_box(&g));
        if self.needs_subtree_raster(node, shape_bounds)? {
            let reason = ImportReportKind::ShapeAsPixels;
            return self.rasterize_node_as_layer(node, parent_style, parent_transform, paint_ctx, reason);
        }
        if filter_use(&node.style, self.id_index) == FilterUse::Undrawable {
            return self.emit_without_effect(node, parent_style, parent_transform, paint_ctx);
        }

        let (blend, sub_blend) = parse_blend_mode(&node.style);
        if blend != LayerBlend::Normal {
            return self.emit_blended_layer(node, parent_style, parent_transform, blend, sub_blend, paint_ctx);
        }
        if let Some(orig) = sub_blend {
            self.cur_notes
                .push(ImportReportKind::BlendModeSubstituted { original: orig });
        }

        match node.kind {
            NodeKind::Image => self.emit_image_node(node),
            NodeKind::Group | NodeKind::Svg | NodeKind::Switch | NodeKind::Link => {
                self.emit_container_node(node, paint_ctx)
            }
            NodeKind::Path
            | NodeKind::Rect
            | NodeKind::Circle
            | NodeKind::Ellipse
            | NodeKind::Line
            | NodeKind::Polyline
            | NodeKind::Polygon => self.emit_shape_node(node, parent_style, parent_transform, paint_ctx),
            NodeKind::Text => self.emit_text_node(node, parent_style, parent_transform, paint_ctx, false),
            NodeKind::FlowRoot => self.emit_text_node(node, parent_style, parent_transform, paint_ctx, true),
            NodeKind::ForeignObject => Ok(()),
        }
    }

    fn emit_text_node(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        paint_ctx: &PaintContext,
        is_flow_root: bool,
    ) -> Result<(), SvgImportError> {
        let Some(&xml_node) = self.node_by_xml_id.get(&node.xml_id) else {
            return Ok(());
        };
        let mut next_id = self.next_item_id;
        let mut alloc = || {
            let id = ItemId(next_id);
            next_id = next_id.saturating_add(1);
            id
        };
        let action = import_text_node(
            node,
            xml_node,
            is_flow_root,
            self.sheet,
            self.id_index,
            self.embedded_fonts,
            self.caller_fonts,
            paint_ctx,
            self.limits,
            self.cancelled,
            &mut alloc,
        )?;
        self.next_item_id = next_id;
        match action {
            TextImportAction::Items(items) => {
                self.push_imported_texts(node, items)?;
                Ok(())
            }
            TextImportAction::FallbackRaster { reason } => {
                self.rasterize_node_as_layer(node, parent_style, parent_transform, paint_ctx, reason)
            }
            TextImportAction::Empty => Ok(()),
        }
    }

    fn push_imported_texts(
        &mut self,
        node: &ResolvedNode,
        items: Vec<ImportedTextItem>,
    ) -> Result<(), SvgImportError> {
        let mut clips = self.resolve_node_clips(node, None)?;
        let opacity = node.style.opacity.clamp(0.0, 1.0);
        let primary_clip = clips.pop();
        let extra_clips = clips;
        let wrap = opacity < 0.9999 || primary_clip.is_some() || items.len() > 1;

        for extra in &extra_clips {
            let mut cg = GroupItem::new(self.alloc_id());
            cg.clip = Some(Arc::new(extra.clone()));
            self.cur_records.push(Record::Group(cg));
        }
        if wrap {
            let mut g = GroupItem::new(self.alloc_id());
            g.opacity = opacity;
            g.clip = primary_clip.map(Arc::new);
            g.name = node.display_name().map(bounded_name);
            self.cur_records.push(Record::Group(g));
        }
        for mut built in items {
            let story_slot = self.cur_slots.len();
            self.cur_slots
                .push(Slot::TextStory(Resource::from(built.story_bytes)));
            let result_slot = self.cur_slots.len();
            self.cur_slots
                .push(Slot::TextResult(Resource::from(built.result_bytes)));
            let mut media_slots = Vec::with_capacity(built.media_images.len());
            for img in built.media_images {
                media_slots.push(self.cur_slots.len());
                self.cur_slots.push(Slot::Image(img));
            }
            built.item.story_slot = story_slot;
            built.item.result_slot = result_slot;
            built.item.media = media_slots.into();
            self.cur_records.push(Record::Text(Box::new(built.item)));
            for note in built.notes {
                if !self.cur_notes.contains(&note) {
                    self.cur_notes.push(note);
                }
            }
        }
        if wrap {
            self.cur_records.push(Record::End);
        }
        for _ in 0..extra_clips.len() {
            self.cur_records.push(Record::End);
        }
        Ok(())
    }

    fn emit_blended_layer(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        blend: LayerBlend,
        sub_blend: Option<ImportSubstitutedBlend>,
        paint_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        self.flush_current_vector_layer(Arc::from("Shapes"), false, 1.0, LayerBlend::Normal);
        let name = node_layer_name(node, "Layer");
        if let Some(orig) = sub_blend {
            self.cur_notes
                .push(ImportReportKind::BlendModeSubstituted { original: orig });
        }
        let mut stripped = node.clone();
        stripped.style.props.remove("mix-blend-mode");
        let layer_opacity = stripped.style.opacity.clamp(0.0, 1.0) as f32;
        stripped.style.opacity = 1.0;
        self.emit_node(&stripped, parent_style, parent_transform, paint_ctx)?;
        self.flush_current_vector_layer(name, !node.is_visible(), layer_opacity, blend);
        Ok(())
    }

    fn emit_image_node(&mut self, node: &ResolvedNode) -> Result<(), SvgImportError> {
        let Some(href) = node.xlink_href.as_deref() else {
            return Ok(());
        };
        let (x, y, w, h) = image_node_rect(node);
        let par = node.attrs.get("preserveAspectRatio").map(String::as_str);
        if let Some(img_obj) = decode_embedded_image(
            href,
            x,
            y,
            w,
            h,
            par,
            node.world_transform,
            self.caller_fonts,
            self.limits,
            self.cancelled,
        )? {
            let local_w = w.unwrap_or(f64::from(img_obj.image.extent[0]));
            let local_h = h.unwrap_or(f64::from(img_obj.image.extent[1]));
            let local_bounds =
                (local_w > 0.0 && local_h > 0.0).then_some([x, y, x + local_w, y + local_h]);
            let own_clips = self.resolve_node_clips(node, local_bounds)?;
            let (final_img, notes) = self.clipped_by_groups(img_obj, own_clips)?;
            if let Some(final_img) = final_img {
                self.flush_current_vector_layer(Arc::from("Shapes"), false, 1.0, LayerBlend::Normal);
                self.layers.push(LayerDraft::Image {
                    name: node_layer_name(node, "Image"),
                    hidden: !node.is_visible(),
                    opacity: (node.style.opacity * self.accumulated_group_opacity()).clamp(0.0, 1.0)
                        as f32,
                    blend: LayerBlend::Normal,
                    object: final_img,
                    report_notes: notes,
                });
            }
        } else if !is_external_reference(href) && [w, h].iter().all(|side| side.is_none_or(|side| side > 0.0)) {
            let name = node_layer_name(node, "Image").to_string();
            self.report.push_layer(not_imported("SVG picture"), None, name, !node.is_visible());
        }
        Ok(())
    }

    fn emit_container_node(
        &mut self,
        node: &ResolvedNode,
        paint_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        let mut marked_group = None;
        if node.kind == NodeKind::Group {
            let mut next_id = self.next_item_id;
            let mut alloc = || {
                let id = ItemId(next_id);
                next_id = next_id.saturating_add(1);
                id
            };
            if let Some(res) = try_import_marked_capy_text_group(
                node,
                self.node_by_xml_id,
                self.sheet,
                self.id_index,
                self.embedded_fonts,
                self.caller_fonts,
                paint_ctx,
                self.limits,
                self.cancelled,
                &mut alloc,
            )? {
                self.next_item_id = next_id;
                if res.consumed_indices.len() == node.children.len()
                    && res.skipped_grandchildren.is_empty()
                {
                    return self.push_imported_texts(node, vec![res.item]);
                }
                marked_group = Some(res);
            }
        }

        let mut clips = self.resolve_node_clips(node, None)?;
        let opacity = node.style.opacity.clamp(0.0, 1.0);
        let has_name = node.display_name().is_some();
        let primary_clip = clips.pop();
        let extra_clips = clips;
        let wrap_group = opacity < 0.9999 || primary_clip.is_some() || has_name;

        for extra in &extra_clips {
            let mut cg = GroupItem::new(self.alloc_id());
            cg.clip = Some(Arc::new(extra.clone()));
            self.group_stack.push(cg.clone());
            self.cur_records.push(Record::Group(cg));
        }

        if wrap_group {
            let mut g = GroupItem::new(self.alloc_id());
            g.opacity = opacity;
            g.clip = primary_clip.map(Arc::new);
            g.name = node.display_name().map(bounded_name);
            self.group_stack.push(g.clone());
            self.cur_records.push(Record::Group(g));
        }

        let (main_index, mut pending_item, consumed_indices, skipped_grandchildren) =
            match marked_group {
                Some(res) => (
                    Some(res.main_index),
                    Some(res.item),
                    res.consumed_indices,
                    res.skipped_grandchildren,
                ),
                None => (None, None, std::collections::HashSet::new(), HashMap::new()),
            };
        for (idx, child) in node.children.iter().enumerate() {
            if main_index == Some(idx)
                && let Some(item) = pending_item.take()
            {
                self.push_imported_texts(child, vec![item])?;
                continue;
            }
            if consumed_indices.contains(&idx) {
                continue;
            }
            if let Some(skip_set) = skipped_grandchildren.get(&idx) {
                let mut trimmed = child.clone();
                trimmed.children = child
                    .children
                    .iter()
                    .enumerate()
                    .filter(|(ci, _)| !skip_set.contains(ci))
                    .map(|(_, c)| c.clone())
                    .collect();
                if !trimmed.children.is_empty() {
                    self.emit_node(&trimmed, &node.style, node.world_transform, paint_ctx)?;
                }
                continue;
            }
            self.emit_node(child, &node.style, node.world_transform, paint_ctx)?;
        }

        if wrap_group {
            self.group_stack.pop();
            self.cur_records.push(Record::End);
        }
        for _ in 0..extra_clips.len() {
            self.group_stack.pop();
            self.cur_records.push(Record::End);
        }
        Ok(())
    }

    fn emit_shape_node(
        &mut self,
        node: &ResolvedNode,
        parent_style: &ComputedStyle,
        parent_transform: Affine64,
        paint_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        let Some((local_geom, live_shape)) = build_shape_geometry(node) else {
            return Ok(());
        };
        let local_bounds = object_box(&local_geom);
        let elem_opacity = node.style.opacity.clamp(0.0, 1.0);
        let fill_op = node
            .style
            .get("fill-opacity")
            .and_then(parse_opacity_value)
            .unwrap_or(1.0);
        let stroke_op = node
            .style
            .get("stroke-opacity")
            .and_then(parse_opacity_value)
            .unwrap_or(1.0);

        let fill_res = resolve_paint(
            node.style.get("fill"),
            true,
            fill_op,
            node.style.color,
            self.id_index,
            self.sheet,
            node.units,
            local_bounds,
            node.world_transform,
            paint_ctx,
            self.limits,
        );
        let stroke_res = resolve_paint(
            node.style.get("stroke"),
            false,
            stroke_op,
            node.style.color,
            self.id_index,
            self.sheet,
            node.units,
            local_bounds,
            node.world_transform,
            paint_ctx,
            self.limits,
        );

        let needs = |reason| [&fill_res, &stroke_res].iter().any(|paint| matches!(paint, ResolvedPaint::NeedsRaster(r) if *r == reason));
        if needs(RasterPaintReason::MeshGradient) {
            return self.emit_without_effect(node, parent_style, parent_transform, paint_ctx);
        }
        if needs(RasterPaintReason::Pattern) {
            let reason = ImportReportKind::PatternFillAsPixels;
            return self.rasterize_node_as_layer(node, parent_style, parent_transform, paint_ctx, reason);
        }

        let fill_paint = match fill_res {
            ResolvedPaint::Paint(p) => Some(p),
            _ => None,
        };
        let stroke_params = parse_stroke_params(&node.style, node.units);
        let stroke_paint = match stroke_res {
            ResolvedPaint::Paint(p) if stroke_params.width > 0.0 => Some(p),
            _ => None,
        };

        let has_markers = matches!(
            node.kind,
            NodeKind::Path | NodeKind::Line | NodeKind::Polyline | NodeKind::Polygon
        ) && (node.style.get("marker-start").is_some()
            || node.style.get("marker-mid").is_some()
            || node.style.get("marker-end").is_some());

        if fill_paint.is_none() && stroke_paint.is_none() && !has_markers {
            return Ok(());
        }

        let dashes = node
            .style
            .get("stroke-dasharray")
            .and_then(|v| parse_dasharray(v, node.units));
        let dash_offset = node
            .style
            .get("stroke-dashoffset")
            .and_then(|v| node.units.resolve_length(v, LengthAxis::Other))
            .unwrap_or(0.0);

        let Ok(world_geom) = local_geom.transformed(|p| node.world_transform.map(p)) else {
            return Ok(());
        };
        let world_shape = live_shape.and_then(|s| s.transformed(node.world_transform));
        let mut clips = self.resolve_node_clips(node, Some(local_bounds))?;
        let clip = clips.pop();
        let extra_clips = clips;
        let fill_rule = parse_fill_rule(&node.style);
        let paint_order = parse_paint_order(&node.style);

        let tx_scale = if stroke_params.non_scaling {
            1.0
        } else {
            let [a, b, c, d, _, _] = node.world_transform.0;
            (a * d - b * c).abs().sqrt().max(1e-4)
        };
        let scaled_stroke = |paint: Paint| Stroke {
            paint,
            width: stroke_params.width * tx_scale,
            cap: stroke_params.cap,
            join: stroke_params.join,
            miter_limit: stroke_params.miter_limit,
            profile: None,
            unknown: None,
        };

        let need_group = elem_opacity < 0.9999
            || (dashes.is_some() && fill_paint.is_some() && stroke_paint.is_some())
            || has_markers;

        let marker_ctx = PaintContext {
            context_fill: fill_paint.clone(),
            context_stroke: stroke_paint.clone(),
        };

        for extra in &extra_clips {
            let mut cg = GroupItem::new(self.alloc_id());
            cg.clip = Some(Arc::new(extra.clone()));
            self.group_stack.push(cg.clone());
            self.cur_records.push(Record::Group(cg));
        }

        if need_group {
            let mut g = GroupItem::new(self.alloc_id());
            g.opacity = elem_opacity;
            g.clip = clip.map(Arc::new);
            g.hidden = !node.is_visible();
            g.name = node.display_name().map(bounded_name);
            self.cur_records.push(Record::Group(g));

            for slot in paint_order {
                match slot {
                    PaintSlot::Fill => {
                        if let Some(ref fp) = fill_paint {
                            let mut item = PathItem::new(
                                self.alloc_id(),
                                Arc::new(world_geom.clone()),
                                Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                                    paint: fp.clone(),
                                    unknown: None,
                                })])),
                            );
                            item.fill_rule = fill_rule;
                            item.shape = world_shape.map(Arc::new);
                            self.cur_records.push(Record::Path(item));
                        }
                    }
                    PaintSlot::Stroke => {
                        if let Some(ref sp) = stroke_paint {
                            let geom_for_stroke = match &dashes {
                                Some(pat) => dash_geometry(&local_geom, pat, dash_offset)
                                    .and_then(|dg| dg.transformed(|p| node.world_transform.map(p)).ok()),
                                None => Some(world_geom.clone()),
                            };
                            if let Some(sg) = geom_for_stroke {
                                let item = PathItem::new(
                                    self.alloc_id(),
                                    Arc::new(sg),
                                    Arc::new(Style::new(vec![PaintEntry::Stroke(scaled_stroke(
                                        sp.clone(),
                                    ))])),
                                );
                                self.cur_records.push(Record::Path(item));
                            }
                        }
                    }
                    PaintSlot::Markers => {
                        if has_markers {
                            self.emit_markers_for_shape(
                                node,
                                &local_geom,
                                stroke_params.width,
                                &marker_ctx,
                            )?;
                        }
                    }
                }
            }
            self.cur_records.push(Record::End);
        } else {
            let mut entries = Vec::with_capacity(2);
            let mut final_geom = world_geom;
            let mut final_shape = world_shape;
            for slot in paint_order {
                match slot {
                    PaintSlot::Fill => {
                        if let Some(ref fp) = fill_paint {
                            entries.push(PaintEntry::Fill(Fill {
                                paint: fp.clone(),
                                unknown: None,
                            }));
                        }
                    }
                    PaintSlot::Stroke => {
                        if let Some(ref sp) = stroke_paint {
                            if let Some(ref pat) = dashes {
                                let Some(dg) = dash_geometry(&local_geom, pat, dash_offset)
                                    .and_then(|g| g.transformed(|p| node.world_transform.map(p)).ok())
                                else {
                                    continue;
                                };
                                final_geom = dg;
                                final_shape = None;
                            }
                            entries.push(PaintEntry::Stroke(scaled_stroke(sp.clone())));
                        }
                    }
                    PaintSlot::Markers => {}
                }
            }
            if !entries.is_empty() {
                let mut item = PathItem::new(
                    self.alloc_id(),
                    Arc::new(final_geom),
                    Arc::new(Style::new(entries)),
                );
                item.fill_rule = fill_rule;
                item.hidden = !node.is_visible();
                item.name = node.display_name().map(bounded_name);
                item.shape = final_shape.map(Arc::new);
                item.clip = clip.map(Arc::new);
                self.cur_records.push(Record::Path(item));
            }
        }
        for _ in 0..extra_clips.len() {
            self.group_stack.pop();
            self.cur_records.push(Record::End);
        }
        Ok(())
    }

    fn emit_markers_for_shape(
        &mut self,
        node: &ResolvedNode,
        local_geom: &PathGeometry,
        stroke_width: f64,
        marker_ctx: &PaintContext,
    ) -> Result<(), SvgImportError> {
        let vertices = extract_marker_vertices(local_geom);
        if vertices.is_empty() {
            return Ok(());
        }
        let lookup = |prop: &str| -> Option<roxmltree::Node<'a, 'input>> {
            let url = extract_url_token(node.style.get(prop)?)?;
            let id = url.strip_prefix('#')?;
            self.id_index
                .get(id)
                .copied()
                .filter(|n| n.tag_name().name() == "marker")
        };
        let m_start = lookup("marker-start");
        let m_mid = lookup("marker-mid");
        let m_end = lookup("marker-end");

        for v in vertices {
            let marker_node = match v.kind {
                MarkerPos::Start => m_start,
                MarkerPos::Mid => m_mid,
                MarkerPos::End => m_end,
            };
            let Some(mnode) = marker_node else { continue };
            if self.marker_stack.contains(&mnode.id()) || self.marker_stack.len() >= 8 {
                continue;
            }
            let mstyle = ComputedStyle::resolve(mnode, None, self.sheet, node.units, self.limits);
            if mstyle.display_none {
                continue;
            }
            let munits = node.units.with_font_size(mstyle.font_size);
            let mw = mnode
                .attribute("markerWidth")
                .and_then(|s| munits.resolve_length(s, LengthAxis::X))
                .unwrap_or(3.0);
            let mh = mnode
                .attribute("markerHeight")
                .and_then(|s| munits.resolve_length(s, LengthAxis::Y))
                .unwrap_or(3.0);
            if !(mw > 0.0 && mh > 0.0) {
                continue;
            }
            let use_stroke_width = !mnode
                .attribute("markerUnits")
                .is_some_and(|s| s.eq_ignore_ascii_case("userSpaceOnUse"));
            if use_stroke_width && stroke_width <= 1e-9 {
                continue;
            }
            let unit_scale = if use_stroke_width { stroke_width } else { 1.0 };
            let vb = mnode.attribute("viewBox").and_then(parse_view_box);
            let par = mnode
                .attribute("preserveAspectRatio")
                .and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
            let inner_units = match vb {
                Some(vrect) => UnitContext {
                    viewport_w: vrect.width,
                    viewport_h: vrect.height,
                    ..munits
                },
                None => UnitContext {
                    viewport_w: mw,
                    viewport_h: mh,
                    ..munits
                },
            };
            let ref_x = mnode
                .attribute("refX")
                .and_then(|s| inner_units.resolve_length(s, LengthAxis::X))
                .unwrap_or(0.0);
            let ref_y = mnode
                .attribute("refY")
                .and_then(|s| inner_units.resolve_length(s, LengthAxis::Y))
                .unwrap_or(0.0);
            let vb_tx = match vb {
                Some(vrect) => viewbox_transform(vrect, mw, mh, par),
                None => Affine64::default(),
            };
            let ref_mapped = vb_tx.map([ref_x, ref_y]);
            let orient_deg = match mnode.attribute("orient").map(str::trim) {
                Some("auto") => v.angle_rad.to_degrees(),
                Some("auto-start-reverse") => {
                    let deg = v.angle_rad.to_degrees();
                    if v.kind == MarkerPos::Start {
                        deg + 180.0
                    } else {
                        deg
                    }
                }
                Some(raw) => parse_angle_degrees(raw).unwrap_or(0.0),
                None => 0.0,
            };
            let local_m = affine_translate(v.point[0], v.point[1])
                .compose(affine_rotate(orient_deg, 0.0, 0.0))
                .compose(affine_scale(unit_scale, unit_scale))
                .compose(affine_translate(-ref_mapped[0], -ref_mapped[1]))
                .compose(vb_tx);
            let marker_world = node.world_transform.compose(local_m);
            let children = resolve_subtree_elements(
                mnode,
                &mstyle,
                inner_units,
                marker_world,
                self.sheet,
                self.id_index,
                self.limits,
                self.cancelled,
            )?;
            self.marker_stack.push(mnode.id());
            let mut emit_res = Ok(());
            for child in &children {
                if let Err(e) = self.emit_node(child, &mstyle, marker_world, marker_ctx) {
                    emit_res = Err(e);
                    break;
                }
            }
            self.marker_stack.pop();
            emit_res?;
        }
        Ok(())
    }

    fn resolve_node_clips(
        &mut self,
        node: &ResolvedNode,
        local_bounds: Option<[f64; 4]>,
    ) -> Result<Vec<(PathGeometry, FillRule)>, SvgImportError> {
        let mut clips: Vec<(PathGeometry, FillRule)> = Vec::new();
        if let Some((clip_tx, rect)) = node.viewport_clip
            && let Some(g) = view_rect_geometry(rect, clip_tx)
        {
            clips.push((g, FillRule::NonZero));
        }
        if let Some(clip_path) = self.clip_path_of(node) {
            if let Some(clip) = self.resolve_clip_path_node(clip_path, node, local_bounds, 0)? {
                clips.push(clip);
            } else {
                let name = node_layer_name(node, "Shapes").to_string();
                self.report.push_layer(ImportReportKind::ClippingDropped, None, name, !node.is_visible());
            }
        }
        if let Some(mask_clips) = self.try_resolve_plain_mask_as_clips(node, local_bounds)? {
            clips.extend(mask_clips);
        }
        Ok(clips)
    }

    fn try_resolve_plain_mask_as_clips(
        &self,
        host: &ResolvedNode,
        local_bounds: Option<[f64; 4]>,
    ) -> Result<Option<Vec<(PathGeometry, FillRule)>>, SvgImportError> {
        let Some(raw_mask) = host.style.get("mask") else {
            return Ok(None);
        };
        let Some(url) = extract_url_token(raw_mask) else {
            return Ok(None);
        };
        let Some(id) = url.strip_prefix('#') else {
            return Ok(None);
        };
        let Some(&mask_node) = self.id_index.get(id) else {
            return Ok(None);
        };
        if mask_node.tag_name().name() != "mask" {
            return Ok(None);
        }
        let mask_style =
            ComputedStyle::resolve(mask_node, None, self.sheet, host.units, self.limits);
        if mask_style.display_none || mask_style.opacity < 0.9999 {
            return Ok(None);
        }
        if filter_use(&mask_style, self.id_index) != FilterUse::Absent
            || has_valid_url_ref(mask_style.get("mask"), self.id_index, "mask")
            || has_valid_url_ref(mask_style.get("clip-path"), self.id_index, "clipPath")
        {
            return Ok(None);
        }
        let alpha_mode = mask_node
            .attribute("mask-type")
            .or_else(|| mask_style.get("mask-type"))
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("alpha"));

        let content_obb = mask_node
            .attribute("maskContentUnits")
            .is_some_and(|v| v.eq_ignore_ascii_case("objectBoundingBox"));
        let base_tx = if content_obb {
            let Some(b) = local_bounds else {
                return Ok(None);
            };
            let bw = b[2] - b[0];
            let bh = b[3] - b[1];
            if !(bw > 1e-6 && bh > 1e-6) {
                return Ok(None);
            }
            host.world_transform
                .compose(Affine64([bw, 0.0, 0.0, bh, b[0], b[1]]))
        } else {
            host.world_transform
        };
        let content_units = if content_obb {
            UnitContext::root(1.0, 1.0)
        } else {
            host.units
        };
        let children = resolve_subtree_elements(
            mask_node,
            &mask_style,
            content_units,
            base_tx,
            self.sheet,
            self.id_index,
            self.limits,
            self.cancelled,
        )?;
        let mut parts = Vec::new();
        if !collect_plain_mask_shapes(&children, alpha_mode, self.id_index, &mut parts) {
            return Ok(None);
        }
        let Some(merged) = merge_clip_geometries(parts) else {
            return Ok(None);
        };

        let mut clips = vec![merged];
        let mask_units_user = mask_node
            .attribute("maskUnits")
            .is_some_and(|v| v.eq_ignore_ascii_case("userSpaceOnUse"));
        if mask_units_user {
            let has_explicit_box = mask_node.attribute("x").is_some()
                || mask_node.attribute("y").is_some()
                || mask_node.attribute("width").is_some()
                || mask_node.attribute("height").is_some();
            if has_explicit_box {
                let mx = mask_node
                    .attribute("x")
                    .and_then(|v| host.units.resolve_length(v, LengthAxis::X))
                    .unwrap_or(-0.1 * host.units.viewport_w);
                let my = mask_node
                    .attribute("y")
                    .and_then(|v| host.units.resolve_length(v, LengthAxis::Y))
                    .unwrap_or(-0.1 * host.units.viewport_h);
                let mw = mask_node
                    .attribute("width")
                    .and_then(|v| host.units.resolve_length(v, LengthAxis::X))
                    .unwrap_or(1.2 * host.units.viewport_w);
                let mh = mask_node
                    .attribute("height")
                    .and_then(|v| host.units.resolve_length(v, LengthAxis::Y))
                    .unwrap_or(1.2 * host.units.viewport_h);
                if !(mw > 0.0 && mh > 0.0 && mw.is_finite() && mh.is_finite()) {
                    return Ok(None);
                }
                let mask_rect = ViewRect {
                    x: mx,
                    y: my,
                    width: mw,
                    height: mh,
                };
                if let Some(rect_geom) = view_rect_geometry(mask_rect, host.world_transform) {
                    let shape_hull = clips[0].0.hull();
                    let rect_hull = rect_geom.hull();
                    let inside = shape_hull[0] >= rect_hull[0] - 0.5
                        && shape_hull[1] >= rect_hull[1] - 0.5
                        && shape_hull[2] <= rect_hull[2] + 0.5
                        && shape_hull[3] <= rect_hull[3] + 0.5;
                    if !inside {
                        clips.push((rect_geom, FillRule::NonZero));
                    }
                }
            }
        } else {
            let obb_ratio = |attr: &str, default: f64| -> Option<f64> {
                match mask_node.attribute(attr) {
                    None => Some(default),
                    Some(raw) => {
                        let s = raw.trim();
                        if let Some(p) = s.strip_suffix('%') {
                            p.trim().parse::<f64>().ok().map(|v| v * 0.01)
                        } else {
                            s.parse::<f64>().ok()
                        }
                    }
                }
            };
            let (Some(mx), Some(my), Some(mw), Some(mh)) = (
                obb_ratio("x", -0.1),
                obb_ratio("y", -0.1),
                obb_ratio("width", 1.2),
                obb_ratio("height", 1.2),
            ) else {
                return Ok(None);
            };
            if !(mw > 0.0 && mh > 0.0) {
                return Ok(None);
            }
            let covers_full = mx <= 0.0 && my <= 0.0 && mx + mw >= 1.0 && my + mh >= 1.0;
            if !covers_full {
                let Some(b) = local_bounds else {
                    return Ok(None);
                };
                let bw = b[2] - b[0];
                let bh = b[3] - b[1];
                if !(bw > 1e-6 && bh > 1e-6) {
                    return Ok(None);
                }
                let mask_rect = ViewRect {
                    x: b[0] + mx * bw,
                    y: b[1] + my * bh,
                    width: mw * bw,
                    height: mh * bh,
                };
                if let Some(rect_geom) = view_rect_geometry(mask_rect, host.world_transform) {
                    clips.push((rect_geom, FillRule::NonZero));
                }
            }
        }

        Ok(Some(clips))
    }

    fn resolve_clip_path_node(
        &self,
        cp_node: roxmltree::Node<'a, 'input>,
        host: &ResolvedNode,
        local_bounds: Option<[f64; 4]>,
        depth: usize,
    ) -> Result<Option<(PathGeometry, FillRule)>, SvgImportError> {
        if depth > 8 {
            return Ok(None);
        }
        let cp_style = ComputedStyle::resolve(cp_node, None, self.sheet, host.units, self.limits);
        if cp_style.display_none {
            return Ok(None);
        }
        let obb = cp_node
            .attribute("clipPathUnits")
            .is_some_and(|v| v.eq_ignore_ascii_case("objectBoundingBox"));
        let cp_own_tx = cp_node
            .attribute("transform")
            .and_then(|s| parse_transform_attr(s, host.units))
            .unwrap_or_default();
        let base_tx = if obb {
            let Some(b) = local_bounds else {
                return Ok(None);
            };
            let bw = b[2] - b[0];
            let bh = b[3] - b[1];
            if !(bw > 1e-6 && bh > 1e-6) {
                return Ok(None);
            }
            host.world_transform
                .compose(Affine64([bw, 0.0, 0.0, bh, b[0], b[1]]))
                .compose(cp_own_tx)
        } else {
            host.world_transform.compose(cp_own_tx)
        };
        let cp_units = if obb {
            UnitContext::root(1.0, 1.0)
        } else {
            host.units
        };
        let resolved_children = resolve_subtree_elements(
            cp_node,
            &cp_style,
            cp_units,
            base_tx,
            self.sheet,
            self.id_index,
            self.limits,
            self.cancelled,
        )?;
        let mut parts = Vec::new();
        collect_clip_shapes(&resolved_children, &mut parts);
        Ok(merge_clip_geometries(parts))
    }
}

const LETTERS_WITHOUT_FONT: ImportReportKind = ImportReportKind::TextSettingNotKept { setting: ImportTextSetting::Font };

fn clips_to_letters(clip_path: roxmltree::Node<'_, '_>) -> bool {
    clip_path.descendants().any(|node| node.tag_name().name() == "text")
}

fn not_imported(key: &str) -> ImportReportKind {
    ImportReportKind::UnrecognizedLayerData { key: key.into() }
}

fn node_contains_text(node: &ResolvedNode) -> bool {
    matches!(node.kind, NodeKind::Text | NodeKind::FlowRoot)
        || node.children.iter().any(node_contains_text)
}

fn collect_plain_mask_shapes<'a, 'input>(
    nodes: &[ResolvedNode],
    alpha_mode: bool,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    out: &mut Vec<(PathGeometry, FillRule)>,
) -> bool {
    for node in nodes {
        if !node.is_visible() {
            continue;
        }
        if node.style.opacity < 0.9999 {
            return false;
        }
        if filter_use(&node.style, id_index) != FilterUse::Absent
            || has_valid_url_ref(node.style.get("mask"), id_index, "mask")
            || has_valid_url_ref(node.style.get("clip-path"), id_index, "clipPath")
        {
            return false;
        }
        let (blend, sub_blend) = parse_blend_mode(&node.style);
        if blend != LayerBlend::Normal || sub_blend.is_some() {
            return false;
        }
        match node.kind {
            NodeKind::Group | NodeKind::Svg | NodeKind::Switch | NodeKind::Link => {
                if node.viewport_clip.is_some() {
                    return false;
                }
                if !collect_plain_mask_shapes(&node.children, alpha_mode, id_index, out) {
                    return false;
                }
            }
            NodeKind::Path
            | NodeKind::Rect
            | NodeKind::Circle
            | NodeKind::Ellipse
            | NodeKind::Line
            | NodeKind::Polyline
            | NodeKind::Polygon => {
                let stroke_raw = node
                    .style
                    .get("stroke")
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(sr) = stroke_raw
                    && !sr.eq_ignore_ascii_case("none")
                {
                    let sw = parse_stroke_params(&node.style, node.units).width;
                    if sw > 0.0 {
                        return false;
                    }
                }
                let fill_raw = node
                    .style
                    .get("fill")
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if fill_raw.is_some_and(|s| s.eq_ignore_ascii_case("none")) {
                    continue;
                }
                if fill_raw.is_some_and(|s| {
                    extract_url_token(s).is_some()
                        || s.eq_ignore_ascii_case("context-fill")
                        || s.eq_ignore_ascii_case("context-stroke")
                }) {
                    return false;
                }
                let rgba = match fill_raw {
                    None => [0, 0, 0, 255],
                    Some(raw) => match parse_css_color(raw, node.style.color) {
                        Some(c) => c,
                        None => return false,
                    },
                };
                let fill_op = node
                    .style
                    .get("fill-opacity")
                    .and_then(parse_opacity_value)
                    .unwrap_or(1.0);
                let eff_alpha = (f64::from(rgba[3]) / 255.0) * fill_op;
                if eff_alpha < 0.9999 {
                    return false;
                }
                if !alpha_mode && (rgba[0] != 255 || rgba[1] != 255 || rgba[2] != 255) {
                    return false;
                }
                let Some((geom, _)) = build_shape_geometry(node) else {
                    return false;
                };
                let Ok(world) = geom.transformed(|p| node.world_transform.map(p)) else {
                    return false;
                };
                let Some(closed) = close_geometry_for_clip(&world) else {
                    return false;
                };
                out.push((closed, parse_fill_rule(&node.style)));
            }
            NodeKind::Image | NodeKind::Text | NodeKind::FlowRoot | NodeKind::ForeignObject => {
                return false;
            }
        }
    }
    true
}

fn collect_clip_shapes(nodes: &[ResolvedNode], out: &mut Vec<(PathGeometry, FillRule)>) {
    for node in nodes {
        if !node.is_visible() {
            continue;
        }
        if let Some((geom, _)) = build_shape_geometry(node)
            && let Ok(world) = geom.transformed(|p| node.world_transform.map(p))
            && let Some(closed) = close_geometry_for_clip(&world)
        {
            out.push((closed, parse_clip_rule(&node.style)));
        }
        if !node.children.is_empty() {
            collect_clip_shapes(&node.children, out);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FilterUse {
    Absent,
    Drawable,
    Undrawable,
}

fn filter_use<'a, 'input>(
    style: &ComputedStyle,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
) -> FilterUse {
    const FUNCTIONS: [&str; 10] = [
        "blur", "brightness", "contrast", "drop-shadow", "grayscale", "hue-rotate", "invert", "opacity", "saturate", "sepia",
    ];
    let raw = style.get("filter").unwrap_or_default().replace(['"', '\''], "");
    let mut names = raw.split([' ', ')']).filter_map(|word| word.split_once('(')).map(|(name, _)| name.to_ascii_lowercase());
    let drawable = if names.any(|name| FUNCTIONS.contains(&name.as_str())) {
        FilterValueListParser::from(raw.as_str()).all(|value| match value {
            Ok(FilterValue::Url(id)) => id_index.get(id).is_some_and(|target| target.tag_name().name() == "filter"),
            other => other.is_ok(),
        })
    } else if has_valid_url_ref(Some(&raw), id_index, "filter") {
        true
    } else {
        return FilterUse::Absent;
    };
    if drawable { FilterUse::Drawable } else { FilterUse::Undrawable }
}

fn loses_filter_inside<'a, 'input>(
    node: &ResolvedNode,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
) -> bool {
    node.children.iter().any(|child| filter_use(&child.style, id_index) == FilterUse::Undrawable || loses_filter_inside(child, id_index))
}

fn has_valid_url_ref<'a, 'input>(
    prop: Option<&str>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    expected_tag: &str,
) -> bool {
    let Some(raw) = prop else { return false };
    let Some(url) = extract_url_token(raw) else {
        return false;
    };
    let Some(id) = url.strip_prefix('#') else {
        return false;
    };
    id_index
        .get(id)
        .is_some_and(|n| n.tag_name().name() == expected_tag)
}

fn node_layer_name(node: &ResolvedNode, fallback: &str) -> Arc<str> {
    if let Some(n) = node.display_name() {
        let clean = bounded_name(n);
        if !clean.is_empty() {
            return clean;
        }
    }
    Arc::from(fallback)
}

fn assemble_document(
    canvas_size: [u32; 2],
    source_name: &str,
    layers: Vec<LayerDraft>,
    report: &mut SvgImportReport,
) -> Result<Document, SvgImportError> {
    let mut artwork =
        Artwork::new(canvas_size).map_err(|e| SvgImportError::InvalidSvg(e.to_owned()))?;
    if let Some(comp) = artwork.compositions.get_mut(artwork.root) {
        comp.blend = BlendSpace::Perceptual;
    }
    let root_stack = artwork
        .compositions
        .get(artwork.root)
        .ok_or_else(|| SvgImportError::InvalidSvg("missing root composition".into()))?
        .result;

    let mut front_to_back: Vec<OccurrenceHandle> = Vec::with_capacity(layers.len().max(1));

    if layers.is_empty() {
        let vec_obj = VectorObject::default();
        let vec_h = artwork
            .vectors
            .insert(PortableId::random(), vec_obj)
            .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
        let name = default_empty_name(source_name);
        let occ = Occurrence::new(OccurrenceContent::Vector(vec_h), name);
        let occ_h = artwork
            .occurrences
            .insert(PortableId::random(), occ)
            .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
        front_to_back.push(occ_h);
    } else {
        for layer in layers.into_iter().rev() {
            match layer {
                LayerDraft::Vector {
                    name,
                    hidden,
                    opacity,
                    blend,
                    records,
                    slots,
                    report_notes,
                } => {
                    let vec_obj = if slots.is_empty() {
                        VectorObject::from_records(records)
                    } else {
                        VectorObject::with_slots(
                            VectorObject::from_records(records).chunks().to_vec(),
                            slots.into(),
                        )
                    };
                    vec_obj
                        .validate()
                        .map_err(|e| SvgImportError::InvalidSvg(e.to_owned()))?;
                    let vec_h = artwork
                        .vectors
                        .insert(PortableId::random(), vec_obj)
                        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
                    let occ_id = PortableId::random();
                    let mut occ = Occurrence::new(OccurrenceContent::Vector(vec_h), name.clone());
                    occ.visible = !hidden;
                    occ.opacity = opacity;
                    occ.blend = blend;
                    let occ_h = artwork
                        .occurrences
                        .insert(occ_id, occ)
                        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
                    for note in report_notes {
                        report.push_layer(note, Some(occ_id), name.to_string(), hidden);
                    }
                    front_to_back.push(occ_h);
                }
                LayerDraft::Image {
                    name,
                    hidden,
                    opacity,
                    blend,
                    object,
                    report_notes,
                } => {
                    object
                        .validate()
                        .map_err(|e| SvgImportError::InvalidSvg(e.clone()))?;
                    let obj_h = artwork
                        .objects
                        .insert(PortableId::random(), object)
                        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
                    let occ_id = PortableId::random();
                    let mut occ = Occurrence::new(OccurrenceContent::Objects(obj_h), name.clone());
                    occ.visible = !hidden;
                    occ.opacity = opacity;
                    occ.blend = blend;
                    let occ_h = artwork
                        .occurrences
                        .insert(occ_id, occ)
                        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
                    for note in report_notes {
                        report.push_layer(note, Some(occ_id), name.to_string(), hidden);
                    }
                    front_to_back.push(occ_h);
                }
            }
        }
    }

    *artwork
        .stacks
        .get_mut(root_stack)
        .ok_or_else(|| SvgImportError::InvalidSvg("missing root stack".into()))? = Stack {
        entries: front_to_back,
    };

    if !report.is_clean() {
        artwork
            .import_reports
            .insert(PortableId::random(), report.to_record(artwork.root))
            .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
        for occ_id in report.marked_occurrence_ids() {
            let Some(occ_handle) = artwork.occurrences.resolve(occ_id) else {
                continue;
            };
            let items = report.notes_for_occurrence(occ_id);
            if !items.is_empty() {
                artwork
                    .import_notes
                    .insert(
                        PortableId::random(),
                        ImportNoteRecord {
                            occurrence: occ_handle,
                            items,
                        },
                    )
                    .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
            }
        }
    }

    let document = Document::from_artwork(artwork)
        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
    document
        .validate_integrity()
        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
    Ok(document)
}

enum RecordTree {
    Leaf(Record),
    Group(GroupItem, Vec<RecordTree>),
}

fn finalize_layer_records(records: Vec<Record>) -> Vec<Record> {
    let mut stack: Vec<(Option<GroupItem>, Vec<RecordTree>)> = vec![(None, Vec::new())];
    for rec in records {
        match rec {
            Record::Group(g) => stack.push((Some(g), Vec::new())),
            Record::End => {
                if stack.len() > 1
                    && let Some((Some(g), children)) = stack.pop()
                    && !children.is_empty()
                {
                    stack
                        .last_mut()
                        .unwrap()
                        .1
                        .push(RecordTree::Group(g, children));
                }
            }
            other => {
                stack.last_mut().unwrap().1.push(RecordTree::Leaf(other));
            }
        }
    }
    while stack.len() > 1 {
        if let Some((Some(g), children)) = stack.pop()
            && !children.is_empty()
        {
            stack
                .last_mut()
                .unwrap()
                .1
                .push(RecordTree::Group(g, children));
        }
    }
    fn emit_front_to_back(nodes: Vec<RecordTree>, out: &mut Vec<Record>) {
        for node in nodes.into_iter().rev() {
            match node {
                RecordTree::Leaf(r) => out.push(r),
                RecordTree::Group(g, children) => {
                    out.push(Record::Group(g));
                    emit_front_to_back(children, out);
                    out.push(Record::End);
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some((_, roots)) = stack.pop() {
        emit_front_to_back(roots, &mut out);
    }
    out
}

fn default_empty_name(source_name: &str) -> Arc<str> {
    let stem = source_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(source_name);
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
    let clean = bounded_name(stem);
    if clean.is_empty() {
        Arc::from("SVG")
    } else {
        clean
    }
}
