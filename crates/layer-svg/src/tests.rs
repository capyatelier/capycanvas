use crate::limits::{
    SvgImportError, SvgImportLimits, decode_data_uri, read_bounded, sniff_svg,
};
use crate::style::{LengthAxis, UnitContext, Visibility, parse_css_color, parse_transform_attr};
use crate::{NodeKind, parse_svg_tree};
use std::io::Write;
use std::sync::atomic::AtomicBool;

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn sniff_svg_handles_prologues_namespaces_and_rejects_other_formats() {
    assert!(sniff_svg(b"<svg xmlns='http://www.w3.org/2000/svg'/>"));
    assert!(sniff_svg(
        b"\xEF\xBB\xBF  <?xml version=\"1.0\"?>\n<!-- hi -->\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"\" [ <!ENTITY ns_ai \"x\"> ]>\n<svg width=\"10\" height=\"10\"/>"
    ));
    assert!(sniff_svg(b"<svg:svg xmlns:svg='http://www.w3.org/2000/svg'/>"));
    assert!(!sniff_svg(b"<html><body><svg/></body></html>"));
    assert!(!sniff_svg(b"\x89PNG\r\n\x1a\n"));
    assert!(!sniff_svg(b"8BPS\x00\x01"));
    assert!(!sniff_svg(b"<?xml version=\"1.0\"?><plist/>"));
    assert!(!sniff_svg(b""));
}

#[test]
fn hostile_entity_bombs_and_external_entities_are_rejected_before_allocation() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();

    let billion_laughs = br#"<?xml version="1.0"?>
<!DOCTYPE svg [
  <!ENTITY a "aaaaaaaaaa">
  <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
  <!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">
]>
<svg width="10" height="10"><text>&c;</text></svg>"#;
    assert_eq!(
        parse_svg_tree(billion_laughs, &limits, &cancel).err(),
        Some(SvgImportError::EntityLimitExceeded)
    );

    let external_entity = br#"<!DOCTYPE svg [
  <!ENTITY secret SYSTEM "file:///etc/passwd">
]>
<svg width="10" height="10"><text>&secret;</text></svg>"#;
    assert_eq!(
        parse_svg_tree(external_entity, &limits, &cancel).err(),
        Some(SvgImportError::EntityLimitExceeded)
    );

    let param_entity = br#"<!DOCTYPE svg [
  <!ENTITY % pe "foo">
]>
<svg width="10" height="10"/>"#;
    assert_eq!(
        parse_svg_tree(param_entity, &limits, &cancel).err(),
        Some(SvgImportError::EntityLimitExceeded)
    );

    let small_limits = SvgImportLimits {
        max_expanded_bytes: 512,
        ..SvgImportLimits::default()
    };
    let big_val = "x".repeat(200);
    let quadratic = format!(
        "<!DOCTYPE svg [ <!ENTITY big \"{big_val}\"> ]><svg width=\"10\" height=\"10\"><text>&big;&big;&big;&big;</text></svg>"
    );
    assert_eq!(
        parse_svg_tree(quadratic.as_bytes(), &small_limits, &cancel).err(),
        Some(SvgImportError::EntityLimitExceeded)
    );
}

#[test]
fn illustrator_safe_dtd_entities_and_switch_pick_plain_svg_fallback() {
    let cancel = AtomicBool::new(false);
    let svg = br##"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [
  <!ENTITY ns_ai "http://ns.adobe.com/AdobeIllustrator/10.0/">
  <!ENTITY ns_svg "http://www.w3.org/2000/svg">
]>
<svg xmlns="&ns_svg;" width="200" height="100" viewBox="0 0 200 100">
  <switch>
    <foreignObject requiredExtensions="&ns_ai;" width="1" height="1">
      <rect id="private-copy" width="10" height="10"/>
    </foreignObject>
    <g id="real-art">
      <rect id="box" x="10" y="20" width="80" height="40" fill="#ff0000"/>
    </g>
  </switch>
</svg>"##;
    let parsed = parse_svg_tree(svg, &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(parsed.canvas_size, [200, 100]);
    assert_eq!(parsed.root_children.len(), 1);
    assert_eq!(parsed.root_children[0].id.as_deref(), Some("real-art"));
    assert_eq!(parsed.root_children[0].children.len(), 1);
    assert_eq!(parsed.root_children[0].children[0].id.as_deref(), Some("box"));
    assert!(!parsed.flags.has_foreign_objects);
}

#[test]
fn size_depth_element_use_and_cancellation_limits_never_panic() {
    let cancel = AtomicBool::new(true);
    let simple = b"<svg width='10' height='10'><rect width='5' height='5'/></svg>";
    assert_eq!(
        parse_svg_tree(simple, &SvgImportLimits::default(), &cancel).err(),
        Some(SvgImportError::Cancelled)
    );

    let ok = AtomicBool::new(false);
    let tiny = SvgImportLimits {
        max_file_bytes: 16,
        ..SvgImportLimits::default()
    };
    assert!(matches!(
        parse_svg_tree(simple, &tiny, &ok),
        Err(SvgImportError::TooLarge(_))
    ));

    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let huge = format!("<svg width='10' height='10'>{}</svg>", " ".repeat(200_000));
    enc.write_all(huge.as_bytes()).unwrap();
    let gz = enc.finish().unwrap();
    let gz_limit = SvgImportLimits {
        max_file_bytes: 4096,
        ..SvgImportLimits::default()
    };
    assert!(matches!(
        read_bounded(std::io::Cursor::new(&gz), &gz_limit, &ok),
        Err(SvgImportError::TooLarge(_))
    ));

    let depth_limit = SvgImportLimits {
        max_depth: 5,
        ..SvgImportLimits::default()
    };
    let deep = format!(
        "<svg width='10' height='10'>{}<rect width='1' height='1'/>{}</svg>",
        "<g>".repeat(8),
        "</g>".repeat(8)
    );
    assert_eq!(
        parse_svg_tree(deep.as_bytes(), &depth_limit, &ok).err(),
        Some(SvgImportError::DepthLimitExceeded)
    );

    let elem_limit = SvgImportLimits {
        max_elements: 5,
        ..SvgImportLimits::default()
    };
    let many = format!(
        "<svg width='10' height='10'>{}</svg>",
        "<rect width='1' height='1'/>".repeat(10)
    );
    assert_eq!(
        parse_svg_tree(many.as_bytes(), &elem_limit, &ok).err(),
        Some(SvgImportError::ElementLimitExceeded)
    );

    let cycle = br##"<svg width="10" height="10">
      <defs>
        <g id="a"><use href="#b"/><rect width="2" height="2"/></g>
        <g id="b"><use href="#a"/></g>
      </defs>
      <use href="#a"/>
    </svg>"##;
    let parsed_cycle = parse_svg_tree(cycle, &SvgImportLimits::default(), &ok).unwrap();
    assert_eq!(parsed_cycle.root_children.len(), 1);

    let use_bomb = br##"<svg width="10" height="10">
      <defs>
        <rect id="u0" width="1" height="1"/>
        <g id="u1"><use href="#u0"/><use href="#u0"/><use href="#u0"/><use href="#u0"/></g>
        <g id="u2"><use href="#u1"/><use href="#u1"/><use href="#u1"/><use href="#u1"/></g>
        <g id="u3"><use href="#u2"/><use href="#u2"/><use href="#u2"/><use href="#u2"/></g>
      </defs>
      <use href="#u3"/>
    </svg>"##;
    let use_limit = SvgImportLimits {
        max_use_expansions: 20,
        ..SvgImportLimits::default()
    };
    assert_eq!(
        parse_svg_tree(use_bomb, &use_limit, &ok).err(),
        Some(SvgImportError::UseLimitExceeded)
    );

    let bad_dims = b"<svg width='999999' height='999999'/>";
    assert!(matches!(
        parse_svg_tree(bad_dims, &SvgImportLimits::default(), &ok),
        Err(SvgImportError::UnsupportedDimension { .. })
    ));

    for junk in [
        b"".as_slice(),
        b"<svg",
        b"<svg width='0' height='0'/>",
        b"<svg width='-5' height='10'/>",
        b"\xff\xfe\xfd",
        b"<html></html>",
    ] {
        assert!(parse_svg_tree(junk, &SvgImportLimits::default(), &ok).is_err());
    }
}

#[test]
fn external_references_are_never_fetched_and_data_uris_are_bounded() {
    let cancel = AtomicBool::new(false);
    let limits = SvgImportLimits::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">
      <style>
        @import url("https://example.com/evil.css");
        @font-face { font-family: "Remote"; src: url("https://example.com/f.woff2"); }
        @font-face { font-family: "Local"; src: url("data:font/woff2;base64,AAAA"); }
      </style>
      <script href="https://example.com/evil.js">evil()</script>
      <a href="https://example.com"><rect width="50" height="50"/></a>
      <image href="https://example.com/pic.png" width="50" height="50"/>
      <image xlink:href="../relative.png" width="50" height="50"/>
      <use href="other.svg#icon"/>
    </svg>"#;
    let parsed = parse_svg_tree(svg, &limits, &cancel).unwrap();
    assert_eq!(parsed.flags.outside_pictures, 3);
    let nothing_missing: String =
        std::str::from_utf8(svg).unwrap().lines().filter(|line| !line.contains("<image") && !line.contains("<use")).collect();
    let quiet = crate::import_svg_bytes(nothing_missing.as_bytes(), "quiet.svg", &limits, &cancel).unwrap();
    assert!(quiet.report.items.is_empty(), "{:?}", quiet.report.items);
    assert_eq!(parsed.font_faces.len(), 1);
    assert_eq!(parsed.font_faces[0].family, "Local");

    let (mime, bytes) = decode_data_uri("data:image/png;base64,iVBORw0K", &limits, &cancel).unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(&bytes[..4], b"\x89PNG");
    assert!(decode_data_uri("https://example.com/x.png", &limits, &cancel).is_err());
    let small = SvgImportLimits {
        max_data_uri_bytes: 2,
        ..limits
    };
    assert!(matches!(
        decode_data_uri("data:image/png;base64,iVBORw0K", &small, &cancel),
        Err(SvgImportError::TooLarge(_))
    ));
}

#[test]
fn css_cascade_specificity_inheritance_vars_and_hidden_rules() {
    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" style="--accent: #112233; color: #aa0000; font-size: 20px">
      <style>
        :root { --dark: hsl(210deg, 50%, 20%); --edge: #445566; }
        .dark { --own: 0; fill: var(--dark, rgb(1, 2, 3)); stroke: var(--edge); }
        rect { fill: #00ff00; stroke-width: 2; }
        .card rect { fill: #0000ff; }
        #hero { fill: var(--accent); stroke: currentColor; }
        .forced { fill: #ff00ff !important; }
      </style>
      <g class="card" visibility="hidden" font-size="150%">
        <rect id="hero" fill="#123456" visibility="visible" width="10" height="10"/>
        <rect id="hidden-rect" width="10" height="10"/>
        <rect id="imp" class="forced" style="fill: #000000" width="10" height="10"/>
        <path class="dark" d="M0 0H10V10Z"/>
      </g>
      <g display="none">
        <rect id="gone" visibility="visible" width="10" height="10"/>
      </g>
    </svg>"##;
    let parsed = parse_svg_tree(svg, &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(parsed.root_children.len(), 1);
    let card = &parsed.root_children[0];
    assert_eq!(card.style.visibility, Visibility::Hidden);
    assert!(approx(card.style.font_size, 30.0));
    assert_eq!(card.children.len(), 4);

    let hero = &card.children[0];
    assert_eq!(hero.style.visibility, Visibility::Visible);
    assert_eq!(hero.style.get("fill"), Some("#112233"));
    assert_eq!(
        parse_css_color(hero.style.get("stroke").unwrap(), hero.style.color),
        Some([0xaa, 0x00, 0x00, 255])
    );

    let hidden_rect = &card.children[1];
    assert_eq!(hidden_rect.style.visibility, Visibility::Hidden);
    assert_eq!(hidden_rect.style.get("fill"), Some("#0000ff"));

    let imp = &card.children[2];
    assert_eq!(imp.style.get("fill"), Some("#ff00ff"));

    let dark = &card.children[3];
    assert_eq!((dark.style.get("fill"), dark.style.get("stroke")), (Some("hsl(210deg, 50%, 20%)"), Some("#445566")));
}

#[test]
fn units_viewbox_nested_svg_use_symbol_and_transforms_resolve_accurately() {
    let ctx = UnitContext {
        viewport_w: 400.0,
        viewport_h: 200.0,
        font_size: 20.0,
        root_font_size: 16.0,
    };
    assert!(approx(ctx.resolve_length("1in", LengthAxis::X).unwrap(), 96.0));
    assert!(approx(ctx.resolve_length("72pt", LengthAxis::X).unwrap(), 96.0));
    assert!(approx(ctx.resolve_length("25.4mm", LengthAxis::X).unwrap(), 96.0));
    assert!(approx(ctx.resolve_length("2.54cm", LengthAxis::X).unwrap(), 96.0));
    assert!(approx(ctx.resolve_length("2em", LengthAxis::X).unwrap(), 40.0));
    assert!(approx(ctx.resolve_length("2rem", LengthAxis::X).unwrap(), 32.0));
    assert!(approx(ctx.resolve_length("50%", LengthAxis::X).unwrap(), 200.0));
    assert!(approx(ctx.resolve_length("50%", LengthAxis::Y).unwrap(), 100.0));

    let tx = parse_transform_attr("translate(10, 20) rotate(90 5 5) scale(2)", ctx).unwrap();
    let p = tx.map([2.5, 2.5]);
    assert!(approx(p[0], 15.0) && approx(p[1], 25.0));

    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200" viewBox="0 0 200 100">
      <defs>
        <symbol id="badge" viewBox="0 0 10 10">
          <rect id="dot" x="2" y="2" width="6" height="6"/>
        </symbol>
      </defs>
      <use href="#badge" x="10" y="20" width="20" height="20" fill="#224466"/>
      <svg x="50" y="10" width="40" height="40" viewBox="0 0 80 80">
        <circle id="c" cx="40" cy="40" r="20"/>
      </svg>
    </svg>"##;
    let parsed = parse_svg_tree(svg, &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(parsed.canvas_size, [400, 200]);
    assert!(approx(parsed.root_transform.0[0], 2.0));
    assert_eq!(parsed.root_children.len(), 2);

    let used = &parsed.root_children[0];
    assert_eq!(used.kind, NodeKind::Group);
    assert!(used.from_use);
    assert!(used.viewport_clip.is_some());
    let dot = &used.children[0];
    assert_eq!(dot.style.get("fill"), Some("#224466"));
    let dot_pt = dot.world_transform.map([2.0, 2.0]);
    assert!(approx(dot_pt[0], 28.0) && approx(dot_pt[1], 48.0));

    let nested = &parsed.root_children[1];
    assert_eq!(nested.kind, NodeKind::Svg);
    assert!(nested.viewport_clip.is_some());
    let c = &nested.children[0];
    let c_pt = c.world_transform.map([40.0, 40.0]);
    assert!(approx(c_pt[0], 140.0) && approx(c_pt[1], 60.0));
}

#[test]
fn switch_evaluates_system_language_and_required_features() {
    let cancel = AtomicBool::new(false);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <switch>
        <rect id="fr" systemLanguage="fr" width="10" height="10"/>
        <rect id="unknown-feat" requiredFeatures="http://example.com/nonexistent" width="10" height="10"/>
        <rect id="en" systemLanguage="en-US" requiredFeatures="http://www.w3.org/TR/SVG11/feature#Shape" width="10" height="10"/>
        <rect id="fallback" width="10" height="10"/>
      </switch>
    </svg>"#;
    let parsed = parse_svg_tree(svg, &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(parsed.root_children.len(), 1);
    assert_eq!(parsed.root_children[0].id.as_deref(), Some("en"));
}

#[test]
fn shapes_paths_basic_shapes_groups_opacity_dashes_and_markers_import_as_vectors() {
    use layer_core::authored::vector::{Cap, FillRule, Join, PaintEntry, Record, ShapeKind};
    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240" viewBox="0 0 320 240">
      <defs>
        <marker id="arrow" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
          <path d="M 0 0 L 10 5 L 0 10 Z" fill="context-stroke"/>
        </marker>
      </defs>
      <g id="card" opacity="0.6">
        <title>Hero Card</title>
        <rect id="bg" x="10" y="10" width="120" height="80" rx="8" ry="8" fill="#336699"/>
        <circle id="dot" cx="200" cy="60" r="25" fill="#cc3344" stroke="#111111" stroke-width="3" stroke-linecap="round" stroke-linejoin="bevel" paint-order="stroke fill"/>
        <path id="arc" d="M 20 140 Q 80 100 140 140 A 30 30 0 0 1 200 140 Z" fill="#22aa66" fill-rule="evenodd"/>
        <line id="dashed" x1="20" y1="200" x2="260" y2="200" stroke="#000000" stroke-width="4" stroke-dasharray="20 10" stroke-dashoffset="5" marker-start="url(#arrow)" marker-end="url(#arrow)"/>
      </g>
    </svg>"##;
    let out = crate::import_svg_bytes(svg, "shapes.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(out.report.is_clean(), "clean vector import: {:?}", out.report);
    assert_eq!(out.document.composition().size, [320, 240]);
    out.document.admit(layer_core::ProjectLimits::for_import()).unwrap();
    layer_color::validate_document_color(&out.document).unwrap();

    let vec_obj = out.document.artwork.vectors.iter().next().unwrap().2;
    let records: Vec<&Record> = vec_obj.records().map(|(_, r)| r).collect();
    assert!(records.iter().any(|r| matches!(r, Record::Group(g) if (g.opacity - 0.6).abs() < 1e-4 && g.name.as_deref() == Some("Hero Card"))));
    assert!(records.iter().any(|r| matches!(r, Record::Path(p) if p.name.as_deref() == Some("bg") && matches!(p.shape.as_deref().map(|s| s.kind), Some(ShapeKind::Rectangle { .. })))));
    assert!(records.iter().any(|r| matches!(r, Record::Path(p) if p.name.as_deref() == Some("dot") && matches!(p.shape.as_deref().map(|s| s.kind), Some(ShapeKind::Ellipse)) && matches!(p.style.entries.as_ref(), [PaintEntry::Stroke(st), PaintEntry::Fill(_)] if st.cap == Cap::Round && st.join == Join::Bevel))));
    assert!(records.iter().any(|r| matches!(r, Record::Path(p) if p.name.as_deref() == Some("arc") && p.fill_rule == FillRule::EvenOdd && p.geometry.segment_count() >= 3)));
    let dashed_paths: Vec<_> = records.iter().filter_map(|r| r.path()).filter(|p| p.geometry.subpaths().len() >= 5).collect();
    assert!(!dashed_paths.is_empty(), "dashed line split into dashed subpaths");
    let marker_tris = records
        .iter()
        .filter_map(|r| r.path())
        .filter(|p| p.geometry.subpaths().len() == 1 && p.geometry.subpaths()[0].closed && p.geometry.subpaths()[0].len() == 3)
        .count();
    assert_eq!(marker_tris, 2, "start and end arrow markers emitted as vector shapes");
}

#[test]
fn vector_records_follow_front_to_back_paint_order() {
    use layer_core::authored::vector::Record;
    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
      <rect id="bg" width="200" height="200" fill="#ffffff"/>
      <g id="card" opacity="0.9">
        <rect id="panel" x="10" y="10" width="100" height="100" fill="#eeeeee"/>
        <circle id="dot" cx="60" cy="60" r="20" fill="#ff0000"/>
      </g>
      <rect id="badge" x="120" y="10" width="60" height="30" fill="#0000ff"/>
    </svg>"##;
    let out = crate::import_svg_bytes(svg, "order.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let vec_obj = out.document.artwork.vectors.iter().next().unwrap().2;
    let summary: Vec<String> = vec_obj
        .records()
        .map(|(_, r)| match r {
            Record::Path(p) => format!("P:{}", p.name.as_deref().unwrap_or("")),
            Record::Group(g) => format!("G:{}", g.name.as_deref().unwrap_or("")),
            Record::End => "END".to_owned(),
            _ => "OTHER".to_owned(),
        })
        .collect();
    assert_eq!(
        summary,
        vec!["P:badge", "G:card", "P:dot", "P:panel", "END", "P:bg"]
    );
}

#[test]
fn ids_that_a_program_made_up_are_no_names() {
    use layer_core::authored::vector::Record;
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:penpot="https://penpot.app/xmlns" width="200" height="200">
      <g id="shape-449b6580-0722-11ec-80f0-ffdf49ffffdb"><penpot:shape penpot:name="Sun" penpot:type="group"/>
        <g id="fills-449b6580-0722-11ec-80f0-ffdf49ffffdb"><circle id="disc" cx="60" cy="60" r="20"/></g>
      </g>
      <g id="shape-4dadc8c0-0722-11ec-80f0-ffdf49ffffdb"><path id="stroke-shape-render-1-4dadc8c0-0722-11ec-80f0-ffdf49ffffdb-0" d="M0 0H50V50Z"/></g>
      <g id="shape-of-water"><path d="M0 100H50V150Z"/></g>
    </svg>"##;
    let out = crate::import_svg_bytes(svg, "names.svg", &SvgImportLimits::default(), &AtomicBool::new(false)).unwrap();
    let artwork = &out.document.artwork;
    let layers: Vec<&str> = artwork.occurrences.iter().map(|(_, _, layer)| &*layer.name).collect();
    assert_eq!(layers, ["shape-of-water", "Layer", "Sun"]);
    let inside: Vec<Option<&str>> = artwork.vectors.iter().flat_map(|(_, _, vector)| vector.records()).filter_map(|(_, record)| match record {
        Record::Group(group) => Some(group.name.as_deref()),
        Record::Path(path) => Some(path.name.as_deref()),
        _ => None,
    }).collect();
    assert_eq!(inside, [None, None, None, Some("disc")]);
}

#[test]
fn gradients_to_k9_and_clips_to_v25_validate_and_save() {
    use layer_core::authored::text::{GradientKind, GradientMix, GradientSpread};
    use layer_core::authored::vector::{FillRule, Paint, PaintEntry};
    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200">
      <defs>
        <linearGradient id="stops-base">
          <stop offset="0%" stop-color="#ff0000"/>
          <stop offset="100%" stop-color="#0000ff" stop-opacity="0.5"/>
        </linearGradient>
        <linearGradient id="lin" xlink:href="#stops-base" x1="0" y1="0" x2="1" y2="1" spreadMethod="reflect" color-interpolation="linearRGB"/>
        <radialGradient id="rad" gradientUnits="userSpaceOnUse" cx="100" cy="100" r="60" fx="80" fy="80" fr="5">
          <stop offset="0" stop-color="#ffffff"/>
          <stop offset="1" stop-color="#000000"/>
        </radialGradient>
        <clipPath id="cp">
          <circle cx="100" cy="100" r="70"/>
        </clipPath>
      </defs>
      <g clip-path="url(#cp)">
        <rect id="r1" x="10" y="10" width="120" height="80" fill="url(#lin)" transform="rotate(15 70 50)"/>
        <circle id="c1" cx="100" cy="100" r="50" fill="url(#rad)"/>
      </g>
    </svg>"##;
    let out = crate::import_svg_bytes(svg, "grads.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(out.report.is_clean(), "gradients and clips import cleanly: {:?}", out.report);
    out.document.admit(layer_core::ProjectLimits::for_import()).unwrap();

    let vec_obj = out.document.artwork.vectors.iter().next().unwrap().2;
    let has_clip_group = vec_obj
        .records()
        .any(|(_, r)| r.group().is_some_and(|g| g.clip.as_ref().is_some_and(|c| c.1 == FillRule::NonZero)));
    assert!(has_clip_group, "clipPath attached as V25 clip");

    let mut found_linear = false;
    let mut found_radial = false;
    for p in vec_obj.records().filter_map(|(_, r)| r.path()) {
        for e in p.style.entries.iter() {
            if let PaintEntry::Fill(f) = e
                && let Paint::Gradient { gradient, .. } = &f.paint
            {
                match gradient.kind {
                    GradientKind::Linear { .. } => {
                        assert_eq!(gradient.spread, GradientSpread::Reflect);
                        assert_eq!(gradient.mix, GradientMix::Linear);
                        assert_eq!([gradient.stops[0].0, gradient.stops.last().unwrap().0], [0.0, 1.0]);
                        found_linear = true;
                    }
                    GradientKind::Radial { radius0, radius1, .. } => {
                        assert!(approx(radius0, 5.0) && approx(radius1, 60.0));
                        found_radial = true;
                    }
                }
            }
        }
    }
    assert!(found_linear && found_radial, "both K9 linear and radial gradients imported");

    let reopened = crate::faithful_tests::saved_and_reopened(&out.document);
    assert_eq!(reopened.artwork.vectors.iter().count(), 1);
    let reopened_vec = reopened.artwork.vectors.iter().next().unwrap().2;
    assert!(reopened_vec.records().any(|(_, r)| r.group().is_some_and(|g| g.clip.is_some())));
    assert_eq!(reopened_vec.records().filter(|(_, r)| r.path().is_some()).count(), 2);
}

#[test]
fn embedded_images_patterns_masks_filters_and_top_level_layers_import_and_report() {
    use layer_core::authored::ImportReportKind;
    let cancel = AtomicBool::new(false);
    let src = layer_core::color::source::rgba8_source([4, 4], |_, _| [20, 180, 90, 255]);
    let mut png_bytes = Vec::new();
    layer_color::photo::write_png(&mut png_bytes, &src).unwrap();
    let b64 = encode_base64(&png_bytes);

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="200" height="200">
          <defs>
            <pattern id="pat" width="10" height="10" patternUnits="userSpaceOnUse">
              <rect width="5" height="5" fill="#ff0000"/>
            </pattern>
            <mask id="msk">
              <rect width="200" height="200" fill="#808080"/>
            </mask>
            <filter id="blur">
              <feGaussianBlur stdDeviation="2"/>
            </filter>
          </defs>
          <g inkscape:groupmode="layer" inkscape:label="Background">
            <rect id="solid" x="0" y="0" width="200" height="200" fill="#eeeeee"/>
          </g>
          <g inkscape:groupmode="layer" inkscape:label="Effects">
            <rect id="patterned" x="10" y="10" width="40" height="40" fill="url(#pat)"/>
            <rect id="masked" x="60" y="10" width="40" height="40" fill="#0044ff" mask="url(#msk)"/>
            <circle id="blurred" cx="140" cy="40" r="20" fill="#ff6600" filter="url(#blur)"/>
            <image id="pic" x="20" y="100" width="40" height="40" href="data:image/png;base64,{b64}"/>
          </g>
        </svg>"##
    );
    let out = crate::import_svg_bytes(svg.as_bytes(), "layers.svg", &SvgImportLimits::default(), &cancel).unwrap();
    out.document.admit(layer_core::ProjectLimits::for_import()).unwrap();
    layer_color::validate_document_color(&out.document).unwrap();

    assert!(out.document.artwork.vectors.iter().count() >= 1, "Background kept as vector layer");
    assert_eq!(out.document.artwork.objects.iter().count(), 4, "pattern + mask + filter + embedded image became picture layers");
    assert!(out.document.import_report().is_some(), "report attached to document");
    assert!(out.report.items.iter().any(|i| i.kind == ImportReportKind::PatternFillAsPixels));
    assert!(!out.report.items.iter().any(|i| i.kind == ImportReportKind::MaskFeatherOrDensityApplied));
    assert!(out.report.items.iter().any(|i| i.kind == ImportReportKind::ShapeAsPixels));
}

#[test]
fn encoding_iso_8859_1_and_utf16_le_be_and_svgz_sniff_and_import() {
    use std::io::Write;
    let cancel = AtomicBool::new(false);

    let mut latin1 = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"80\"><g id=\"g\"><title>Caf".to_vec();
    latin1.push(0xE9);
    latin1.extend_from_slice(b"</title><rect x=\"5\" y=\"5\" width=\"50\" height=\"30\" rx=\"12\" ry=\"6\" fill=\"#cc2211\"/></g></svg>");
    assert!(sniff_svg(&latin1));
    let out_latin1 = crate::import_svg_bytes(&latin1, "latin1.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(out_latin1.report.is_clean());
    let vec_latin1 = out_latin1.document.artwork.vectors.iter().next().unwrap().2;
    assert!(vec_latin1.records().any(|(_, r)| r.group().is_some_and(|g| g.name.as_deref() == Some("Caf\u{00e9}"))));
    assert!(vec_latin1.records().any(|(_, r)| r.path().is_some_and(|p| p.shape.is_none() && p.geometry.segment_count() == 8)));

    let utf_text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"100\"><g><title>Na\u{00ef}ve</title><ellipse cx=\"50\" cy=\"50\" rx=\"30\" ry=\"20\" fill=\"#2244aa\"/></g></svg>";

    let mut utf16le = vec![0xFFu8, 0xFEu8];
    for u in utf_text.encode_utf16() {
        utf16le.extend_from_slice(&u.to_le_bytes());
    }
    assert!(sniff_svg(&utf16le));
    let out_le = crate::import_svg_bytes(&utf16le, "le.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let vec_le = out_le.document.artwork.vectors.iter().next().unwrap().2;
    assert!(vec_le.records().any(|(_, r)| r.group().is_some_and(|g| g.name.as_deref() == Some("Na\u{00ef}ve"))));
    assert!(vec_le.records().any(|(_, r)| r.path().is_some_and(|p| p.shape.is_some())));

    let mut utf16be = vec![0xFEu8, 0xFFu8];
    for u in utf_text.encode_utf16() {
        utf16be.extend_from_slice(&u.to_be_bytes());
    }
    assert!(sniff_svg(&utf16be));
    let out_be = crate::import_svg_bytes(&utf16be, "be.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let vec_be = out_be.document.artwork.vectors.iter().next().unwrap().2;
    assert!(vec_be.records().any(|(_, r)| r.group().is_some_and(|g| g.name.as_deref() == Some("Na\u{00ef}ve"))));

    let utf8_text = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"100\"><g><title>Na\u{00ef}ve</title><ellipse cx=\"50\" cy=\"50\" rx=\"30\" ry=\"20\" fill=\"#2244aa\"/></g></svg>";
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(utf8_text.as_bytes()).unwrap();
    let svgz = gz.finish().unwrap();
    assert!(sniff_svg(&svgz));
    let out_gz = crate::import_svg_reader(std::io::Cursor::new(&svgz), "icon.svgz", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(out_gz.report.is_clean());

    let mut gz16 = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz16.write_all(&utf16le).unwrap();
    let svgz16 = gz16.finish().unwrap();
    assert!(sniff_svg(&svgz16));
    let out_gz16 = crate::import_svg_reader(std::io::Cursor::new(&svgz16), "icon16.svgz", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(out_gz16.report.is_clean());
}

#[test]
fn plain_cut_masks_promote_to_v25_clip_while_soft_masks_rasterize_with_shape_and_text_reports() {
    use layer_core::authored::ImportReportKind;
    let cancel = AtomicBool::new(false);

    let figma_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
      <defs>
        <mask id="figma-alpha" style="mask-type:alpha" maskUnits="userSpaceOnUse" x="10" y="10" width="120" height="80">
          <rect x="10" y="10" width="120" height="80" rx="8" fill="#D9D9D9"/>
        </mask>
        <mask id="white-lum">
          <circle cx="150" cy="140" r="35" fill="#ffffff"/>
        </mask>
      </defs>
      <g mask="url(#figma-alpha)">
        <rect x="0" y="0" width="160" height="100" fill="#3366ff"/>
      </g>
      <g mask="url(#white-lum)">
        <rect x="100" y="100" width="100" height="100" fill="#ff3366"/>
      </g>
    </svg>"##;
    let clean = crate::import_svg_bytes(figma_svg, "figma.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert!(clean.report.is_clean(), "plain cut masks stay clean: {:?}", clean.report);
    assert_eq!(clean.document.artwork.objects.iter().count(), 0, "no rasterized layers for plain cuts");
    let vec_obj = clean.document.artwork.vectors.iter().next().unwrap().2;
    let clipped_groups = vec_obj
        .records()
        .filter(|(_, r)| r.group().is_some_and(|g| g.clip.is_some()))
        .count();
    assert_eq!(clipped_groups, 2, "both alpha and white luminance masks promoted to V25 clips");
    assert_eq!(vec_obj.records().filter(|(_, r)| r.path().is_some()).count(), 2);

    let soft_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
      <defs>
        <mask id="soft">
          <rect x="0" y="0" width="200" height="200" fill="#808080"/>
        </mask>
      </defs>
      <g id="card" mask="url(#soft)">
        <rect x="10" y="10" width="120" height="60" fill="#22aa44"/>
        <text x="20" y="40">Hello</text>
      </g>
    </svg>"##;
    let soft = crate::import_svg_bytes(soft_svg, "soft.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(soft.document.artwork.objects.iter().count(), 1);
    assert!(soft.report.items.iter().any(|i| i.kind == ImportReportKind::ShapeAsPixels));
    assert!(soft.report.items.iter().any(|i| i.kind == ImportReportKind::TextAsPixels));
    assert!(!soft.report.items.iter().any(|i| i.kind == ImportReportKind::MaskFeatherOrDensityApplied));
}

#[test]
fn filtered_600px_stripes_with_drop_shadow_keep_one_to_one_stripes() {
    let cancel = AtomicBool::new(false);
    let src = layer_core::color::source::rgba8_source([600, 40], |x, _| {
        if x % 2 == 0 {
            [10, 20, 240, 255]
        } else {
            [240, 230, 20, 255]
        }
    });
    let mut png_bytes = Vec::new();
    layer_color::photo::write_png(&mut png_bytes, &src).unwrap();
    let b64 = encode_base64(&png_bytes);

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="80">
          <defs>
            <filter id="ds" x="-10%" y="-20%" width="120%" height="160%">
              <feDropShadow dx="4" dy="4" stdDeviation="2" flood-color="#000000" flood-opacity="0.6"/>
            </filter>
          </defs>
          <image x="10" y="10" width="600" height="40" filter="url(#ds)" href="data:image/png;base64,{b64}"/>
        </svg>"##
    );
    let out = crate::import_svg_bytes(svg.as_bytes(), "stripes-shadow.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(out.document.artwork.objects.iter().count(), 1);
    let img_obj = out.document.artwork.objects.iter().next().unwrap().2;
    let [iw, ih] = img_obj.image.extent;
    assert!(iw >= 600 && ih >= 44, "filtered 600px picture must keep full resolution and shadow: {iw}x{ih}");
    let mut rows = img_obj.image.rows();
    let mut row = vec![0u8; img_obj.image.row_bytes()];
    let ox = img_obj.affine.0[4].round() as i32;
    let oy = img_obj.affine.0[5].round() as i32;
    let sample_y = (25 - oy) as u32;
    rows.read(sample_y, &mut row).unwrap();
    for canvas_x in 10..610i32 {
        let px_x = (canvas_x - ox) as usize;
        let p = &row[px_x * 4..px_x * 4 + 4];
        assert!(p[3] > 240, "opaque stripe at x={canvas_x}: {p:?}");
        if (canvas_x - 10) % 2 == 0 {
            assert!(p[2] > 200 && p[0] < 40, "blue stripe lost at x={canvas_x}: {p:?}");
        } else {
            assert!(p[0] > 200 && p[2] < 40, "yellow stripe lost at x={canvas_x}: {p:?}");
        }
    }
    let shadow_y = (53 - oy) as u32;
    rows.read(shadow_y, &mut row).unwrap();
    let shadow_alpha: usize = (14..610i32)
        .filter(|&cx| row[((cx - ox) as usize) * 4 + 3] > 20)
        .count();
    assert!(shadow_alpha > 400, "drop shadow missing below stripes ({shadow_alpha})");
}

#[test]
fn clipped_photo_preserves_native_pixels_across_scale_rotation_and_mirror() {
    use layer_core::authored::vector::{FillRule, PathGeometry};
    use layer_core::authored::{Affine64, Image, ImageInterpolation, ImageObject};

    let cancel = AtomicBool::new(false);
    let pixel_at = |x: u32, y: u32| -> [u8; 4] {
        [
            ((x * 7) % 251) as u8,
            ((y * 13) % 251) as u8,
            ((x ^ y) % 251) as u8,
            255,
        ]
    };
    let src = layer_core::color::source::rgba8_source([400, 200], pixel_at);
    let mut png_bytes = Vec::new();
    layer_color::photo::write_png(&mut png_bytes, &src).unwrap();
    let b64 = encode_base64(&png_bytes);

    let read_px = |img: &layer_core::color::source::SourceImage, x: u32, y: u32| -> [u8; 4] {
        let mut rows = img.rows();
        let mut row = vec![0u8; img.row_bytes()];
        rows.read(y, &mut row).unwrap();
        let o = (x as usize) * 4;
        [row[o], row[o + 1], row[o + 2], row[o + 3]]
    };

    let svg_scaled = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
          <defs><clipPath id="c"><rect x="20" y="10" width="20" height="20"/></clipPath></defs>
          <image x="10" y="10" width="40" height="20" clip-path="url(#c)" href="data:image/png;base64,{b64}"/>
        </svg>"##
    );
    let out_s = crate::import_svg_bytes(svg_scaled.as_bytes(), "clip-scaled.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let obj_s = out_s.document.artwork.objects.iter().next().unwrap().2;
    assert_eq!(obj_s.image.extent, [200, 200], "scaled clipped photo must keep native pixel size");
    assert_eq!(read_px(&obj_s.image, 50, 75), pixel_at(150, 75), "inner pixel must stay bit-exact");
    let pt_s = obj_s.affine.map([50.0, 75.0]);
    assert!(approx(pt_s[0], 25.0) && approx(pt_s[1], 17.5), "scaled clip placement shifted: {pt_s:?}");

    let svg_rot = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
          <defs><clipPath id="c"><rect x="70" y="20" width="20" height="20"/></clipPath></defs>
          <g clip-path="url(#c)">
            <image x="10" y="10" width="40" height="20" transform="rotate(90 50 50)" href="data:image/png;base64,{b64}"/>
          </g>
        </svg>"##
    );
    let out_r = crate::import_svg_bytes(svg_rot.as_bytes(), "clip-rot.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let obj_r = out_r.document.artwork.objects.iter().next().unwrap().2;
    assert_eq!(obj_r.image.extent, [200, 200], "rotated clipped photo must keep native pixel size");
    let orig_rot = crate::style::affine_rotate(90.0, 50.0, 50.0)
        .compose(crate::style::affine_translate(10.0, 10.0))
        .compose(crate::style::affine_scale(0.1, 0.1));
    let inv_orig_rot = orig_rot.inverse().unwrap();
    let orig_uv = inv_orig_rot.map(obj_r.affine.map([100.0, 100.0]));
    assert_eq!(
        read_px(&obj_r.image, 100, 100),
        pixel_at(orig_uv[0].round() as u32, orig_uv[1].round() as u32),
        "rotated inner pixel must stay bit-exact"
    );

    let svg_mir = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
          <defs><clipPath id="c"><rect x="60" y="10" width="20" height="20"/></clipPath></defs>
          <g clip-path="url(#c)">
            <image x="10" y="10" width="40" height="20" transform="translate(100 0) scale(-1 1)" href="data:image/png;base64,{b64}"/>
          </g>
        </svg>"##
    );
    let out_m = crate::import_svg_bytes(svg_mir.as_bytes(), "clip-mir.svg", &SvgImportLimits::default(), &cancel).unwrap();
    let obj_m = out_m.document.artwork.objects.iter().next().unwrap().2;
    assert_eq!(obj_m.image.extent, [200, 200], "mirrored clipped photo must keep native pixel size");
    let orig_mir = crate::style::affine_translate(100.0, 0.0)
        .compose(crate::style::affine_scale(-1.0, 1.0))
        .compose(crate::style::affine_translate(10.0, 10.0))
        .compose(crate::style::affine_scale(0.1, 0.1));
    let inv_orig_mir = orig_mir.inverse().unwrap();
    let mir_uv = inv_orig_mir.map(obj_m.affine.map([60.0, 90.0]));
    assert_eq!(
        read_px(&obj_m.image, 60, 90),
        pixel_at(mir_uv[0].round() as u32, mir_uv[1].round() as u32),
        "mirrored inner pixel must stay bit-exact"
    );

    let svg_empty = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
          <defs><clipPath id="c"><rect x="90" y="90" width="20" height="20"/></clipPath></defs>
          <image x="10" y="10" width="40" height="20" clip-path="url(#c)" href="data:image/png;base64,{b64}"/>
        </svg>"##
    );
    let out_e = crate::import_svg_bytes(svg_empty.as_bytes(), "clip-empty.svg", &SvgImportLimits::default(), &cancel).unwrap();
    assert_eq!(out_e.document.artwork.objects.iter().count(), 0, "empty clip removes picture");

    let singular = ImageObject {
        image: Image::new(src),
        affine: Affine64([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        interpolation: ImageInterpolation::Linear,
        vector: None,
    };
    let clip_geom = PathGeometry::new(vec![layer_core::authored::vector::Subpath::new(
        &[
            layer_core::authored::vector::Anchor::corner([0.0, 0.0]),
            layer_core::authored::vector::Anchor::corner([10.0, 0.0]),
            layer_core::authored::vector::Anchor::corner([10.0, 10.0]),
        ],
        true,
    )])
    .unwrap();
    assert!(matches!(
        crate::raster::clip_image_object(singular, &[(clip_geom, FillRule::NonZero)], &SvgImportLimits::default()).unwrap(),
        crate::raster::ImageClipResult::Unclipped(_)
    ));
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(b2 & 63) as usize] as char } else { '=' });
    }
    out
}
