pub mod dom;
mod effect_area;
pub mod geometry;
pub mod limits;
pub mod paint;
mod own_box;
mod part;
pub mod raster;
pub mod report;
pub mod shapes;
pub mod style;
pub mod text;

#[cfg(test)]
mod faithful_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;

pub use dom::{DocumentFlags, NodeKind, ParsedSvg, ResolvedNode, ViewRect, parse_svg_tree};
pub use limits::{
    SvgImportError, SvgImportLimits, decode_data_uri, is_external_reference, maybe_svg_prefix,
    read_bounded, sniff_svg,
};
pub use raster::{render_svg_preview, render_svg_preview_bytes, render_svg_source_image};
pub use report::{SvgImportOutcome, SvgImportReport};
pub use shapes::{
    import_svg_bytes, import_svg_bytes_with_fonts, import_svg_reader, import_svg_reader_with_fonts,
};
pub use style::{ComputedStyle, FontFaceRule, LengthAxis, UnitContext, Visibility};
