//! Type layers: the words, styles, placement and bend of a layer's `TySh` block and of the
//! document's `Txt2` block, which Photoshop fills once for all of its type layers.
//!
//! [`read_type_layer`] gives a [`TypeText`]. [`write_type_layer`] and [`write_global_text`] write one
//! that Photoshop can go on editing. A block no one reads or writes stays raw in the file.

/// The `TySh` block apart from what its text engine data says.
pub mod envelope;
mod model;
mod path;
mod read;
mod write;

pub use model::{
    RomanDirection, TYPE_LANGUAGES, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeLineRules, TypeLineUp, TypeOutline, TypeParagraph,
    TypePath, TypePosition, TypePunctuation, TypeSetting, TypeShape, TypeStyle, TypeText, TypeWarp, WARP_STYLES, type_language,
};
pub use read::{GlobalText, is_east_asian, read_type_layer};
pub use write::{MAX_TYPE_LAYERS, write_global_text, write_type_layer};

#[cfg(test)]
mod tests;
