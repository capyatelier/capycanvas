//! Retained text for live color previews. Glyphs share GTK's atlas instead of
//! uploading a transparent Cairo image each time a color component changes.
use crate::display_color::ViewColor;
use gtk::{gdk, graphene, pango, prelude::*};
use layer_ui::{ColorReadoutMark, ColorState};
use std::collections::HashMap;

pub(crate) fn layout(widget: &gtk::Widget, font: f64, bold: bool, text: &str) -> pango::Layout {
    let mut description = pango::FontDescription::from_string(layer_ui::ColorArcCaption::FONT_FAMILY);
    description.set_absolute_size(font * pango::SCALE as f64);
    if bold {
        description.set_weight(pango::Weight::Bold);
    }
    let layout = widget.create_pango_layout(Some(text));
    layout.set_font_description(Some(&description));
    layout
}
pub(crate) fn advance(layout: &pango::Layout) -> f64 {
    layout.size().0 as f64 / pango::SCALE as f64
}
pub(crate) fn append(
    snapshot: &gtk::Snapshot,
    layout: &pango::Layout,
    position: [f64; 2],
    rotation: f64,
    centered: bool,
    ink: gdk::RGBA,
) {
    snapshot.save();
    snapshot.translate(&graphene::Point::new(
        position[0] as f32,
        position[1] as f32,
    ));
    snapshot.rotate(rotation as f32);
    snapshot.translate(&graphene::Point::new(
        if centered {
            (-advance(layout) * 0.5) as f32
        } else {
            0.
        },
        -(layout.baseline() as f32 / pango::SCALE as f32),
    ));
    snapshot.append_layout(layout, &ink);
    snapshot.restore();
}

pub(crate) fn draw(
    widget: &gtk::Widget,
    snapshot: &gtk::Snapshot,
    state: &ColorState,
    view: ViewColor,
) {
    let half = widget.width() as f64;
    let font = f64::from(layer_ui::ColorArcCaption::font_size((half * 2.) as f32));
    let mut glyphs = HashMap::new();
    let Some(arc) = state.readout_arc(half as f32, |c, size| {
        let glyph = glyphs.entry((size.to_bits(), c)).or_insert_with(|| layout(widget, size.into(), false, &c.to_string()));
        advance(glyph) as f32
    }) else { return };
    let mut ink = widget.color();
    ink.set_alpha(0.9);
    let label = layout(widget, font, true, state.readout_label());
    let label_width = advance(&label);
    append(snapshot, &label, [2., font + 1.], 0., false, ink);
    if state.readout_out_of_gamut(view.space(),matches!(view,ViewColor::Mapped {..})) {
        append(
            snapshot,
            &layout(widget, font, true, "!"),
            [label_width + 6., font + 1.],
            0.,
            false,
            ink,
        );
    }
    if widget.has_visible_focus() {
        let focus = gtk::gsk::RoundedRect::from_rect(
            graphene::Rect::new(0.25, 0.25, (label_width + 6.5) as f32, (font + 5.5) as f32),
            5.75,
        );
        snapshot.append_border(&focus, &[1.5; 4], &[ink; 4]);
    }
    ink.set_alpha(0.8);
    for (mark, [x, y, rotation]) in arc.marks {
        match mark {
            ColorReadoutMark::Glyph(c) => {
                let glyph = glyphs.entry((arc.font_size.to_bits(), c)).or_insert_with(|| layout(widget, arc.font_size.into(), false, &c.to_string()));
                append(snapshot, glyph, [x.into(), y.into()], rotation.into(), true, ink);
            }
            ColorReadoutMark::Channel([r, g, b]) => {
                let chip = arc.font_size * 0.8;
                let bounds = graphene::Rect::new(-chip * 0.5, -arc.font_size * 0.76, chip, chip);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(x, y));
                snapshot.rotate(rotation);
                snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(bounds, 2.));
                snapshot.append_color(&gdk::RGBA::new(r, g, b, 1.), &bounds);
                snapshot.pop();
                snapshot.restore();
            }
        }
    }
}
