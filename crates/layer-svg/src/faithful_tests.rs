use crate::geometry::{object_box, united};
use crate::text_tests::test_fonts;
use crate::{SvgImportLimits, SvgImportOutcome, import_svg_bytes_with_fonts, render_svg_preview_bytes};
use layer_core::Document;
use layer_core::authored::text::{GradientKind, OutlineSegment, TextResult, TextState};
use layer_core::authored::vector::{Paint, PaintEntry, Record, Style};
use layer_core::authored::{Affine64, CaptureCheckpoint, ImageObject};
use layer_core::package::codec::{OpenOutcome, PreparedPackage, open};
use layer_core::package::ImmutableBacking;
use std::sync::{Arc, atomic::AtomicBool};

struct Row {
    file: &'static str,
    doctype: &'static str,
    root: &'static str,
    drawing: &'static str,
    words: &'static [&'static str],
    notes: &'static [&'static str],
    places: &'static [[f64; 4]],
}

const EMPTY: Row = Row { file: "", doctype: "", root: "", drawing: "", words: &[], notes: &[], places: &[] };

const ROWS: &[Row] = &[
    Row {
        file: "names from other programs in an effect",
        root: r##"xmlns:bx="https://boxy-svg.com""##,
        drawing: r##"<defs><filter id="f" bx:preset="x" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><path d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "names from other programs in a shape",
        root: r##"xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape""##,
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><g inkscape:label="x"><path d="M40 20H120V70Z"/></g></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "names stated inside the drawing",
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g xmlns:serif="http://www.serif.com/" ><g filter="url(#f)"><path serif:id="x" d="M40 20H120V70Z"/></g></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "words the file abbreviates",
        doctype: r##"<!DOCTYPE svg [<!ENTITY st "fill:#4a8">]>"##,
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><path style="&st;" d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "pattern defined in a group",
        drawing: r##"<g><defs><linearGradient id="g"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient><pattern id="a" patternUnits="userSpaceOnUse" x="40" y="20" width="120" height="70"><rect width="120" height="70" fill="url(#g)"/></pattern></defs><rect x="50" y="30" width="80" height="40" fill="url(#a)"/></g>"##,
        notes: &["PatternFillAsPixels"],
        places: &[[50.0, 30.0, 130.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "pattern named by a style sheet",
        drawing: r##"<style>.a{fill:url(#a)}</style><g><g><linearGradient id="g"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient><pattern id="a" patternUnits="userSpaceOnUse" x="40" y="20" width="120" height="70"><rect width="120" height="70" fill="url(#g)"/></pattern></g></g><rect class="a" x="50" y="30" width="80" height="40"/>"##,
        notes: &["PatternFillAsPixels"],
        places: &[[50.0, 30.0, 130.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "effect defined in a group",
        drawing: r##"<g><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs></g><g filter="url(#f)"><path d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "repeated shape defined in a group",
        drawing: r##"<g fill="none"><path id="s" d="M40 20H120V70Z"/><g><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></g></g><g filter="url(#f)"><use xlink:href="#s"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "mask that takes its color from a group",
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g fill="#fff"><mask id="m"><rect x="60" y="0" width="40" height="120"/></mask></g><g filter="url(#f)"><rect x="40" y="20" width="80" height="50" mask="url(#m)"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[80.0, 30.0, 120.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "mask made of letters",
        drawing: r##"<defs><mask id="m"><text x="20" y="70" fill="#fff" font-family="Open Sans" font-size="30">Mask</text></mask></defs><rect width="200" height="120" mask="url(#m)"/>"##,
        notes: &["ShapeAsPixels"],
        places: &[[22.75, 47.0, 93.5, 70.25]],
        ..EMPTY
    },
    Row {
        file: "picture cut to letters",
        drawing: r##"<clipPath id="c"><text x="20" y="50" transform="translate(30 20)" font-family="Open Sans" font-size="30">Clip</text></clipPath><rect width="200" height="120" clip-path="url(#c)"/>"##,
        notes: &["ShapeAsPixels"],
        places: &[[51.75, 47.0, 100.75, 77.25]],
        ..EMPTY
    },
    Row {
        file: "two effects with quoted names",
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="0"/></filter><filter id="h" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="0" dy="10"/></filter></defs><g style="filter: url(&quot;#f&quot;) url(&quot;#h&quot;);"><path d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "effect the file no longer has",
        drawing: r##"<defs><filter id="side" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#side)"><path filter="url(#gone)" d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "patterned letters in a cut group",
        drawing: r##"<defs><linearGradient id="g"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient><pattern id="a" patternUnits="userSpaceOnUse" x="40" y="20" width="120" height="70"><rect width="120" height="70" fill="url(#g)"/></pattern><clipPath id="c"><rect x="0" y="0" width="80" height="120"/></clipPath></defs><g clip-path="url(#c)"><text x="40" y="70" fill="url(#a)" font-family="Open Sans" font-size="30">Bible</text></g>"##,
        notes: &["PatternFillAsPixels", "TextAsPixels"],
        places: &[[42.75, 47.0, 80.0, 70.25]],
        ..EMPTY
    },
    Row {
        file: "color fading to clear black",
        drawing: r##"<linearGradient id="g"><stop stop-color="#0ff0fc"/><stop offset="1" stop-opacity="0"/></linearGradient><rect width="200" height="120" fill="url(#g)"/>"##,
        places: &[[0.0, 0.0, 200.0, 120.0]],
        ..EMPTY
    },
    Row {
        file: "outline fading to clear white",
        drawing: r##"<linearGradient id="g" color-interpolation="linearRGB"><stop stop-color="#d00"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient><rect x="20" y="20" width="160" height="80" fill="none" stroke-width="10" stroke="url(#g)"/>"##,
        places: &[[20.0, 20.0, 180.0, 100.0]],
        ..EMPTY
    },
    Row {
        file: "line ends between words",
        drawing: "<text x=\"10\" y=\"50\" font-family=\"Open Sans\" font-size=\"30\" style=\"white-space:pre\">\n  Up\n  to</text><text x=\"10\" y=\"100\" font-family=\"Open Sans\" font-size=\"30\">Lower\none</text>",
        words: &["   Up   to", "Lower one"],
        places: &[[36.0, 28.25, 124.25, 57.25], [12.75, 78.25, 155.75, 100.25]],
        ..EMPTY
    },
    Row {
        file: "letters fading in",
        drawing: r##"<linearGradient id="g"><stop stop-color="#d00" stop-opacity=".2"/><stop offset="1" stop-color="#00d"/></linearGradient><text x="20" y="70" fill="url(#g)" font-family="Open Sans" font-size="30">Fade</text>"##,
        words: &["Fade"],
        places: &[[23.0, 47.0, 85.75, 70.25]],
        ..EMPTY
    },
    Row {
        file: "second line on a path",
        drawing: r##"<defs><path id="p" d="M20 90Q100 10 180 90"/></defs><text font-family="Open Sans" font-size="16"><textPath xlink:href="#p"><tspan>News from</tspan><tspan x="0" dy="1em">LMEC and</tspan></textPath></text>"##,
        words: &["News from", "LMEC and"],
        places: &[[13.25, 42.5, 88.5, 88.75], [24.25, 55.75, 85.75, 100.5]],
        ..EMPTY
    },
    Row {
        file: "moved letters on a path",
        drawing: r##"<defs><path id="p" d="M20 90Q100 10 180 90"/></defs><text font-family="Open Sans" font-size="20"><textPath xlink:href="#p">AV<tspan dx="50">AV</tspan></textPath></text>"##,
        words: &["AVAV"],
        places: &[[14.25, 35.5, 107.75, 90.0]],
        ..EMPTY
    },
    Row {
        file: "centered lines on a path",
        drawing: r##"<defs><path id="p" d="M20 90Q100 10 180 90"/></defs><text font-family="Open Sans" font-size="16" text-anchor="middle"><textPath xlink:href="#p" startOffset="50%"><tspan>Upper</tspan><tspan x="0" dy="16">Lower one</tspan></textPath></text>"##,
        words: &["Upper", "Lower one"],
        places: &[[75.75, 39.75, 125.0, 54.5], [65.25, 57.25, 133.25, 73.0]],
        ..EMPTY
    },
    Row {
        file: "letters standing on their lowest edge",
        drawing: r##"<text x="20" y="60" dominant-baseline="ideographic" font-family="Open Sans" font-size="30">Hxg</text>"##,
        words: &["Hxg"],
        places: &[[22.75, 29.5, 73.5, 58.5]],
        ..EMPTY
    },
    Row {
        file: "stretched letters hanging from their top",
        drawing: r##"<text x="20" y="40" dominant-baseline="text-before-edge" textLength="70" lengthAdjust="spacingAndGlyphs" font-family="Open Sans" font-size="30">Hxg</text>"##,
        words: &["Hxg"],
        notes: &["TextSettingNotKept"],
        places: &[[23.75, 50.25, 89.25, 79.25]],
        ..EMPTY
    },
    Row {
        file: "letters on two baselines",
        drawing: r##"<text x="20" y="60" font-family="Open Sans" font-size="40">H<tspan font-size="24" alignment-baseline="hanging">H</tspan></text>"##,
        words: &["HH"],
        places: &[[23.75, 31.5, 65.0, 80.5]],
        ..EMPTY
    },
    Row {
        file: "letters centered on two sizes",
        drawing: r##"<text x="20" y="60" font-family="Arimo" font-size="60" dominant-baseline="middle">x<tspan font-size="30" alignment-baseline="central">H</tspan></text>"##,
        words: &["xH"],
        places: &[[20.75, 44.0, 69.25, 75.75]],
        ..EMPTY
    },
    Row {
        file: "spread letters around their middle",
        drawing: r##"<text x="100" y="60" text-anchor="middle" font-family="Arimo" font-size="20" textLength="150">interrogate</text>"##,
        words: &["interrogate"],
        notes: &["TextSettingNotKept"],
        places: &[[26.25, 45.5, 174.25, 64.25]],
        ..EMPTY
    },
    Row {
        file: "spread letters up to their end",
        drawing: r##"<text x="180" y="60" text-anchor="end" font-family="Arimo" font-size="20" textLength="150">interrogate</text>"##,
        words: &["interrogate"],
        notes: &["TextSettingNotKept"],
        places: &[[31.25, 45.5, 179.25, 64.25]],
        ..EMPTY
    },
    Row {
        file: "spread letters in a scaled group",
        drawing: r##"<g text-anchor="middle" font-family="Arimo" font-size="110"><text x="1000" y="600" transform="scale(.1)" textLength="900">interrogate</text></g>"##,
        words: &["interrogate"],
        notes: &["TextSettingNotKept"],
        places: &[[55.75, 52.0, 144.5, 62.25]],
        ..EMPTY
    },
    Row {
        file: "spread letters in two places",
        drawing: r##"<text font-family="Arimo" font-size="20"><tspan x="20" y="40" textLength="100">first</tspan><tspan x="60" y="90" textLength="120">second</tspan></text>"##,
        words: &["firstsecond"],
        notes: &["TextSettingNotKept"],
        places: &[[20.25, 25.5, 178.75, 90.25]],
        ..EMPTY
    },
    Row {
        file: "mesh of colors",
        drawing: r##"<defs><meshgradient id="m"><meshrow><meshpatch><stop path="c 1,0 2,0 3,0" stop-color="#c33"/></meshpatch></meshrow></meshgradient></defs><rect x="50" y="30" width="80" height="40" fill="url(#m)"/>"##,
        notes: &["UnrecognizedLayerData"],
        places: &[[50.0, 30.0, 130.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "letters in a mesh of colors",
        drawing: r##"<defs><meshgradient id="m"><meshrow><meshpatch><stop path="c 1,0 2,0 3,0" stop-color="#c33"/></meshpatch></meshrow></meshgradient></defs><text x="20" y="70" fill="url(#m)" font-family="Open Sans" font-size="30">Mesh</text>"##,
        notes: &["UnrecognizedLayerData", "TextAsPixels"],
        places: &[[22.75, 46.75, 94.25, 70.25]],
        ..EMPTY
    },
    Row {
        file: "cut with nothing to cut by",
        drawing: r##"<clipPath id="c"><image width="9" height="9"/></clipPath><rect x="50" y="30" width="80" height="40" clip-path="url(#c)"/>"##,
        notes: &["ClippingDropped"],
        places: &[[50.0, 30.0, 130.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "damaged picture",
        drawing: r##"<image x="50" y="30" width="80" height="40" xlink:href="data:image/png;base64,iVBORw0KGgo="/>"##,
        notes: &["UnrecognizedLayerData"],
        places: &[],
        ..EMPTY
    },
    Row {
        file: "color named for the whole drawing",
        root: r##"fill="none""##,
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><rect width="150" height="100"/><path fill="#000" d="M40 20H120V70Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[60.0, 30.0, 140.0, 80.0]],
        ..EMPTY
    },
    Row {
        file: "shape turned around its middle",
        drawing: r##"<rect x="20" y="40" width="80" height="30" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)"/>"##,
        places: &[[45.0, 15.0, 75.0, 95.0]],
        ..EMPTY
    },
    Row {
        file: "shape turned around its corner",
        drawing: r##"<rect x="80" y="20" width="80" height="30" style="transform-box:fill-box" transform="rotate(90)"/>"##,
        places: &[[50.0, 20.0, 80.0, 100.0]],
        ..EMPTY
    },
    Row {
        file: "shape shrunk toward a named corner",
        drawing: r##"<rect x="60" y="20" width="80" height="30" style="transform-box:fill-box;transform-origin:bottom right" transform="scale(.5)"/>"##,
        places: &[[100.0, 35.0, 140.0, 50.0]],
        ..EMPTY
    },
    Row {
        file: "curve turned around its middle",
        drawing: r##"<path d="M60 80C60 20 140 20 140 80Z" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)"/>"##,
        places: &[[77.5, 17.5, 122.5, 97.5]],
        ..EMPTY
    },
    Row {
        file: "words turned around their middle",
        drawing: r##"<text x="60" y="50" font-family="Open Sans" font-size="20" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)">Turn<tspan x="50" dy="1.2em">two lines</tspan></text>"##,
        words: &["Turntwo lines"],
        notes: &["TextSettingNotKept"],
        places: &[[71.25, 12.75, 110.0, 94.75]],
        ..EMPTY
    },
    Row {
        file: "words on a path turned around their middle",
        drawing: r##"<defs><path id="p" d="M50 70Q100 40 150 70"/></defs><text font-family="Open Sans" font-size="16" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)"><textPath xlink:href="#p">on a path</textPath></text>"##,
        words: &["on a path"],
        places: &[[69.0, 22.75, 93.75, 92.5]],
        ..EMPTY
    },
    Row {
        file: "group turned around its middle",
        drawing: r##"<style>.t{transform-box:fill-box;transform-origin:center}</style><g class="t" transform="rotate(90)"><rect class="t" x="60" y="40" width="80" height="20" transform="rotate(90)"/><rect x="60" y="80" width="20" height="10"/></g>"##,
        places: &[[45.0, 55.0, 125.0, 75.0], [45.0, 25.0, 55.0, 45.0]],
        ..EMPTY
    },
    Row {
        file: "turned shape in an effect",
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><rect x="20" y="40" width="80" height="30" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[65.0, 25.0, 95.0, 105.0]],
        ..EMPTY
    },
    Row {
        file: "turned shape in a pattern",
        drawing: r##"<pattern id="a" patternUnits="userSpaceOnUse" width="200" height="120"><rect x="20" y="40" width="80" height="30" style="transform-box:fill-box;transform-origin:50% 50%" transform="rotate(90)"/></pattern><rect width="200" height="120" fill="url(#a)"/>"##,
        notes: &["PatternFillAsPixels"],
        places: &[[45.0, 15.0, 75.0, 95.0]],
        ..EMPTY
    },
    Row {
        file: "shared shape turned around its middle",
        drawing: r##"<symbol id="r" viewBox="0 0 8 3"><rect width="8" height="3"/></symbol><use xlink:href="#r" width="80" height="30" transform="translate(40 40) rotate(90)" style="transform-box:fill-box;transform-origin:50% 50%"/>"##,
        places: &[[65.0, 15.0, 95.0, 95.0]],
        ..EMPTY
    },
    Row {
        file: "picture turned around a point in it",
        drawing: r##"<image x="60" y="30" width="60" height="20" preserveAspectRatio="none" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVQI12NkYGD4z8DAwMDEAAUADigBA29NMG0AAAAASUVORK5CYII=" style="transform-box:fill-box;transform-origin:10px 100%" transform="rotate(90)"/>"##,
        places: &[[70.0, 40.0, 90.0, 100.0]],
        ..EMPTY
    },
    Row {
        file: "shape with a shadow",
        drawing: r##"<rect x="40" y="30" width="80" height="30" style="filter:drop-shadow(20px 10px 0 #000)"/>"##,
        notes: &["ShapeAsPixels"],
        places: &[[40.0, 30.0, 140.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "blurred shape",
        drawing: r##"<rect x="60" y="40" width="80" height="30" filter="blur(5px)"/>"##,
        notes: &["ShapeAsPixels"],
        places: &[[54.25, 34.25, 145.75, 75.75]],
        ..EMPTY
    },
    Row {
        file: "shadow named once for the drawing",
        root: r##"style="--far:drop-shadow(20px 10px 0 #000)""##,
        drawing: r##"<rect x="40" y="30" width="80" height="30" style="filter:var(--far)"/>"##,
        notes: &["ShapeAsPixels"],
        places: &[[40.0, 30.0, 140.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "large effect in a large effect",
        drawing: r##"<filter id="in" x="-2000%" y="-2000%" width="4000%" height="4000%"><feOffset dx="-60"/></filter><filter id="down" x="-2000%" y="-2000%" width="4000%" height="4000%"><feOffset dy="10"/></filter><g filter="url(#in)"><rect x="210" y="30" width="40" height="30" filter="url(#down)"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[150.0, 40.0, 190.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "shadow named in a style element",
        drawing: r##"<style>@import url("https://fonts.example/css2?family=A:wght@300;400&amp;display=swap"); /* { */ :root /* far, */ {--far:drop-shadow(20px 10px 0 #000)} .b, /* c, */ g /* { */ [id="c,d"]{--near:0;filter:var(--far)}</style><g><rect id="c,d" x="40" y="30" width="80" height="30"/><path d="M150 5H160V15Z"/></g>"##,
        notes: &["ShapeAsPixels"],
        places: &[[40.0, 30.0, 140.0, 70.0], [150.0, 5.0, 160.0, 15.0]],
        ..EMPTY
    },
    Row {
        file: "shadow with sums",
        drawing: r##"<rect x="40" y="30" width="80" height="30" style="filter:drop-shadow(calc(10px + 10px) 10px 0 #000)"/>"##,
        notes: &["UnrecognizedLayerData"],
        places: &[[40.0, 30.0, 120.0, 60.0]],
        ..EMPTY
    },
    Row {
        file: "shadow with sums in an effect",
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><rect x="40" y="30" width="80" height="30" style="filter:blur(calc(1px + 1px))"/></g>"##,
        notes: &["ShapeAsPixels", "UnrecognizedLayerData"],
        places: &[[60.0, 40.0, 140.0, 70.0]],
        ..EMPTY
    },
    Row {
        file: "effect only old browsers know",
        drawing: r##"<rect x="40" y="30" width="80" height="30" style="filter:alpha(opacity=50)"/>"##,
        places: &[[40.0, 30.0, 120.0, 60.0]],
        ..EMPTY
    },
    Row {
        file: "words that look like a named color in an effect",
        root: r##"style="--main:#000""##,
        drawing: r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="20" dy="10"/></filter></defs><g filter="url(#f)"><text x="10" y="50" font-family="Open Sans" font-size="20">a var(--main) b</text></g>"##,
        notes: &["ShapeAsPixels", "TextAsPixels"],
        places: &[[30.75, 44.75, 163.5, 63.25]],
        ..EMPTY
    },
];

fn opened(row: &Row, limits: &SvgImportLimits) -> SvgImportOutcome {
    let Row { file, doctype, root, drawing, .. } = row;
    let xlink = r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;
    let svg = format!(r#"{doctype}<svg {xlink} {root} width="200" height="120">{drawing}</svg>"#);
    import_svg_bytes_with_fonts(svg.as_bytes(), file, limits, &AtomicBool::new(false), Some(test_fonts())).unwrap()
}

pub fn saved_and_reopened(document: &Document) -> Document {
    let cancel = AtomicBool::new(false);
    let checkpoint = CaptureCheckpoint {
        owner: 1,
        document: document.artwork.id,
        session_generation: 0,
        artwork_generation: 0,
        working_generation: 0,
        edit_checkpoint: 0,
    };
    let capture = document.artwork.capture(checkpoint).unwrap();
    let mut saved = Vec::new();
    PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
    match open(backing, layer_core::ProjectLimits::for_import(), &cancel).unwrap() {
        OpenOutcome::Candidate { artwork, .. } => Document::from_artwork(artwork).unwrap(),
        other => panic!("expected a drawing, got {other:?}"),
    }
}

fn around(boxes: impl Iterator<Item = [f64; 4]>) -> [f64; 4] {
    boxes.fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], united)
}

fn mapped([x0, y0, x1, y1]: [f64; 4], place: Affine64) -> [f64; 4] {
    around([[x0, y0], [x1, y0], [x0, y1], [x1, y1]].into_iter().map(|corner| {
        let [x, y] = place.map(corner);
        [x, y, x, y]
    }))
}

fn letter_boxes(result: &TextResult, place: Affine64) -> Vec<[f64; 4]> {
    let inked = result.playback.instances.iter().map(|letter| (letter, &result.playback.outlines[letter.outline as usize]));
    inked
        .filter(|(_, outline)| !outline.contours.is_empty())
        .map(|(letter, outline)| {
            let mut points = Vec::new();
            for contour in outline.contours.iter() {
                let mut pen = contour.start;
                for segment in contour.segments.iter() {
                    let [a, b, to] = match *segment {
                        OutlineSegment::Line(to) => [pen, to, to],
                        OutlineSegment::Cubic(a, b, to) => [a, b, to],
                    };
                    points.extend([0.0, 0.25, 0.5, 0.75].map(|t: f32| {
                        let s = 1.0 - t;
                        let weights = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
                        let on_axis = |axis: usize| [pen, a, b, to].iter().zip(weights).map(|(p, w)| f64::from(p[axis] * w)).sum();
                        [on_axis(0), on_axis(1)]
                    }));
                    pen = to;
                }
            }
            around(points.into_iter().map(|point| {
                let [x, y] = place.compose(letter.transform).map(point);
                [x, y, x, y]
            }))
        })
        .collect()
}

fn picture_box(picture: &ImageObject) -> [f64; 4] {
    let mut rows = picture.image.rows();
    let mut row = vec![0; picture.image.row_bytes()];
    let mut ink = Vec::new();
    for y in 0..picture.image.extent[1] {
        rows.read(y, &mut row).unwrap();
        let solid = row.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[3] > 30);
        ink.extend(solid.map(|(x, _)| [x as f64, f64::from(y), x as f64 + 1.0, f64::from(y) + 1.0]));
    }
    mapped(around(ink.into_iter()), picture.affine)
}

fn assert_even_fades(file: &str, style: &Style) {
    for entry in style.entries.iter() {
        let (PaintEntry::Fill(layer_core::authored::vector::Fill { paint, .. })
        | PaintEntry::Stroke(layer_core::authored::vector::Stroke { paint, .. })) = entry
        else {
            continue;
        };
        let Paint::Gradient { gradient, .. } = paint else { continue };
        assert!(matches!(gradient.kind, GradientKind::Linear { .. }));
        let linear = gradient.mix == layer_core::authored::text::GradientMix::Linear;
        let mixed_in = |color: layer_core::color::RgbColor| match linear {
            true => color.linear_in(layer_core::color::RgbSpace::Srgb).unwrap(),
            false => color.rgba,
        };
        let stops: Vec<(f64, [f32; 4])> = gradient.stops.iter().map(|&(at, color)| (at, mixed_in(color))).collect();
        let (start, end) = (stops[0].1, stops[stops.len() - 1].1);
        for step in 0..=400 {
            let at = f64::from(step) / 400.0;
            let pair = stops.windows(2).find(|pair| at <= pair[1].0).unwrap();
            let part = ((at - pair[0].0) / (pair[1].0 - pair[0].0)) as f32;
            let drawn = |channel: usize| {
                let covered = |stop: [f32; 4]| if channel == 3 { stop[3] } else { stop[channel] * stop[3] };
                covered(pair[0].1) + (covered(pair[1].1) - covered(pair[0].1)) * part
            };
            let wanted: [f32; 4] = std::array::from_fn(|channel| start[channel] + (end[channel] - start[channel]) * at as f32);
            for channel in 0..3 {
                let error = (drawn(channel) - wanted[channel] * wanted[3]).abs() * 255.0;
                assert!(error < 1.0, "{file}: the fade is {error} off at {at}");
            }
        }
    }
}

fn assert_drawn(row: &Row, document: &Document) {
    let mut words = Vec::new();
    let mut places: Vec<[f64; 4]> = document.artwork.objects.iter().map(|(_, _, picture)| picture_box(picture)).collect();
    for (_, _, layer) in document.artwork.vectors.iter() {
        for (_, record) in layer.records().rev() {
            if let Record::Path(path) = record {
                assert_even_fades(row.file, &path.style);
                places.push(object_box(&path.geometry));
            }
            let Record::Text(text) = record else { continue };
            let TextState::Editable { story, result: Some(result), .. } = text.state() else {
                panic!("{}: letters without a picture", row.file);
            };
            story.chars.iter().filter_map(|style| style.paint.as_deref()).for_each(|paint| assert_even_fades(row.file, paint));
            let letters = letter_boxes(result, text.placement);
            let level = text.placement.0[1] == 0.0;
            for line in (0..letters.len().saturating_sub(1)).filter(|_| level) {
                let [this, next] = [letters[line], letters[line + 1]];
                assert!(this[0] < next[0] || next[1] > this[3], "{}: letters change places {letters:?}", row.file);
            }
            words.push(story.text.to_string());
            places.push(around(letters.into_iter()));
        }
    }
    assert_eq!(words, row.words, "{}", row.file);
    assert_eq!(places.len(), row.places.len(), "{}: {places:?}", row.file);
    for (place, wanted) in places.iter().zip(row.places) {
        let close = place.iter().zip(wanted).all(|(a, b)| (a - b).abs() <= 1.0);
        assert!(close, "{}: drawn at {place:?}, browsers draw at {wanted:?}", row.file);
    }
}

fn notes_of(outcome: &SvgImportOutcome) -> Vec<String> {
    let mut notes: Vec<String> = outcome.report.items.iter().map(|item| format!("{:?}", item.kind)).collect();
    notes.dedup();
    notes
}

#[test]
fn drawings_from_other_programs_open_like_in_a_browser_and_stay_so_after_saving() {
    let mut wrong = Vec::new();
    for row in ROWS {
        let checked = std::panic::catch_unwind(|| {
            let outcome = opened(row, &SvgImportLimits::default());
            assert_drawn(row, &outcome.document);
            assert_drawn(row, &saved_and_reopened(&outcome.document));
            let notes = notes_of(&outcome);
            let named = notes.len() == row.notes.len() && notes.iter().zip(row.notes).all(|(note, wanted)| note.starts_with(wanted));
            assert!(named, "{}: noted {notes:?}", row.file);
        });
        if checked.is_err() {
            wrong.push(row.file);
        }
    }
    assert!(wrong.is_empty(), "wrong: {wrong:#?}");
}

#[test]
fn a_part_that_cannot_become_a_picture_stays_without_its_effect_and_is_named() {
    let no_pictures = SvgImportLimits { max_data_uri_bytes: 1000, ..SvgImportLimits::default() };
    let shape = r##"<rect x="50" y="30" width="80" height="40"/>"##;
    let effects = [
        ("SVG filter", r##"<filter id="e"><feOffset dx="9"/></filter><g filter="url(#e)">"##),
        ("SVG mask", r##"<mask id="e"><rect width="99" height="99" fill="#888"/></mask><g mask="url(#e)">"##),
        ("SVG pattern", r##"<pattern id="e" width=".5" height="1"><path d="M0 0H9V9Z" fill="#284"/></pattern><g fill="url(#e)">"##),
    ];
    for (effect, start) in effects {
        let drawing = format!("{start}{shape}</g>").leak();
        let outcome = opened(&Row { file: effect, drawing, places: &[[50.0, 30.0, 130.0, 70.0]], ..EMPTY }, &no_pictures);
        assert_drawn(&Row { file: effect, places: &[[50.0, 30.0, 130.0, 70.0]], ..EMPTY }, &outcome.document);
        let notes = notes_of(&outcome);
        assert!(notes.len() == 1 && notes[0].contains(effect), "{notes:?}");
    }
}

#[test]
fn a_fade_spans_the_drawn_curve() {
    let drawing = r##"<linearGradient id="g" y2="1" x2="0"><stop stop-color="#d00"/><stop offset="1" stop-color="#00d"/></linearGradient><path d="M60 80C60 20 140 20 140 80Z" fill="url(#g)" transform="rotate(180 100 60)"/>"##;
    let document = opened(&Row { drawing, ..EMPTY }, &SvgImportLimits::default()).document;
    let mut spans = Vec::new();
    for (_, _, layer) in document.artwork.vectors.iter() {
        for (_, record) in layer.records() {
            let Record::Path(path) = record else { continue };
            for entry in path.style.entries.iter() {
                if let PaintEntry::Fill(layer_core::authored::vector::Fill { paint: Paint::Gradient { gradient, .. }, .. }) = entry
                    && let GradientKind::Linear { start, end } = gradient.kind
                {
                    spans.push([gradient.transform.map(start)[1], gradient.transform.map(end)[1]].map(f64::round));
                }
            }
        }
    }
    assert_eq!(spans, [[85.0, 40.0]]);
}

#[test]
fn a_preview_shows_a_turned_shape_where_the_drawing_does() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><rect x="20" y="40" width="80" height="30" style="transform-box:fill-box;transform-origin:center" transform="rotate(90)"/></svg>"#;
    let ([width, _], pixels) =
        render_svg_preview_bytes(svg.as_bytes(), 200, &SvgImportLimits::default(), &AtomicBool::new(false), None).unwrap();
    let ink = pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[3] > 30).map(|(at, _)| {
        let [x, y] = [f64::from(at as u32 % width), f64::from(at as u32 / width)];
        [x, y, x + 1.0, y + 1.0]
    });
    assert_eq!(ink.reduce(united), Some([45.0, 15.0, 75.0, 95.0]));
}

#[test]
fn a_large_effect_is_worked_out_only_around_the_canvas() {
    use resvg::{tiny_skia::{IntRect, Pixmap, Transform}, usvg::{Rect, Tree}};
    let limits = SvgImportLimits::default();
    let read = |xml: &str| crate::raster::usvg_tree(xml, &limits, &Arc::default()).unwrap();
    let painted = |tree: &Tree, around: u16| {
        let mut picture = Pixmap::new(200 + 2 * u32::from(around), 120 + 2 * u32::from(around)).unwrap();
        resvg::render(tree, Transform::from_translate(around.into(), around.into()), &mut picture.as_mut());
        picture.clone_rect(IntRect::from_xywh(around.into(), around.into(), 200, 120).unwrap()).unwrap()
    };
    let shadow = r##"<feGaussianBlur in="SourceAlpha" stdDeviation="3"/><feOffset dx="9" dy="5" result="far"/><feFlood flood-color="#264" x="10" y="10"/><feComposite in2="far" operator="in"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>"##;
    let outline = r##"<feMorphology operator="dilate" radius="3"/>"##;
    for (steps, inner, place) in [(shadow, "", ""), (shadow, outline, "matrix(.48 .64 -.96 .72 60 -30)"), (outline, shadow, "translate(60 20)")] {
        let area = r#"x="-300%" y="-300%" width="700%" height="700%""#;
        let nested = if inner.is_empty() { String::new() } else { format!(r##"<filter id="n" {area}>{inner}</filter>"##) };
        let used = if inner.is_empty() { "" } else { r##"filter="url(#n)""## };
        let xml = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><filter id="f" {area}>{steps}</filter>{nested}<g filter="url(#f)" transform="{place}"><path d="M40 30H190L90 90Z" fill="#c52" {used}/><circle cx="196" cy="20" r="9"/></g></svg>"##);
        let whole = read(&xml);
        let limited = read(&crate::effect_area::with_effects_limited_to(&xml, &whole, Rect::from_ltrb(-2.0, -2.0, 202.0, 122.0).unwrap()).unwrap());
        assert!(limited.filters().iter().all(|filter| filter.rect().width() < 400.0 && filter.rect().height() < 400.0));
        assert!(painted(&whole, 100).data() == painted(&limited, 0).data(), "{xml}");
    }
}
