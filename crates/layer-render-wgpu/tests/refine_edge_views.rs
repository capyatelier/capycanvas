mod support;
use layer_core::*;
use layer_render_wgpu::WgpuRasterizer;
use layer_ui::{CommandId, Platform, UiAction, UiSession};
use std::sync::Arc;
use support::*;

const WIDE: [u32; 2] = [320, 240];
const SUBJECT: [u8; 4] = [220, 90, 30, 255];
const BEHIND: [u8; 4] = [20, 160, 70, 255];
const COLUMNS: [u32; 3] = [40, 160, 280];

struct Shown {
    s: UiSession<WgpuRasterizer>,
    now: u64,
}
impl Shown {
    fn new() -> Self {
        Self::of(SUBJECT, BEHIND)
    }
    fn of(subject: [u8; 4], behind: [u8; 4]) -> Self {
        let mut doc = named_document(&["Subject", "Behind"], WIDE, BlendSpace::Linear);
        for (name, color) in [("Subject", subject), ("Behind", behind)] {
            let layer = named_occurrence(&doc, name);
            paint_mut(&mut doc, layer).base = Some(layer_core::authored::PaintBase::new(color::source::rgba8_source(WIDE, |_, _| color).into()));
        }
        let words: Vec<u32> = (0..WIDE[0] / 4 * WIDE[1]).map(|i| match i % (WIDE[0] / 4) { 0..=26 => u32::MAX, 27..=53 => 0x8080_8080, _ => 0 }).collect();
        doc.working.selection = Some(Selection::pixels(Arc::new(SelectionPixels::bytes(WIDE, [0, 0, 216, WIDE[1]], words).unwrap())));
        let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).expect("physical GPU required");
        Self { s: UiSession::new(gpu, doc, WIDE, Platform::Gtk).unwrap(), now: 0 }
    }
    fn invoke(&mut self, command: CommandId) {
        let _ = self.s.dispatch(UiAction::Invoke { command }).unwrap();
    }
    fn pixels(&mut self) -> Vec<u8> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        for settled in 0.. {
            self.now += 16_000_000;
            let _ = self.s.frame(self.now, self.now).unwrap();
            if settled > 3 && !self.s.engine().has_pending_document_edits() && !self.s.engine().raster_backing_pending() { break; }
            assert!(std::time::Instant::now() < deadline, "session edits did not settle");
            std::thread::yield_now();
        }
        self.s.renderer_mut().readback_srgb_rgba8().unwrap()
    }
    fn columns(&mut self) -> [[u8; 3]; 3] {
        let pixels = self.pixels();
        COLUMNS.map(|x| {
            let at = ((WIDE[1] / 2 * WIDE[0] + x) * 4) as usize;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        })
    }
}

fn near(actual: [u8; 3], expected: [u8; 4]) -> bool {
    actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1)
}
fn between(actual: [u8; 3], one: [u8; 4], other: [u8; 4]) -> bool {
    (0..3).all(|c| (one[c].min(other[c])..=one[c].max(other[c])).contains(&actual[c])) && !near(actual, one) && !near(actual, other)
}

#[test]
fn views_show_the_coverage_and_a_masked_copy_keeps_half_covered_pixels_half_covered() {
    let mut shown = Shown::new();
    let original = shown.pixels();
    shown.invoke(CommandId::RefineEdge);
    let below = shown.columns();
    assert!(near(below[0], SUBJECT) && between(below[1], SUBJECT, BEHIND) && near(below[2], BEHIND), "{below:?}");
    for (view, cover) in [(CommandId::EdgeViewWhite, [255; 4]), (CommandId::EdgeViewBlack, [0, 0, 0, 255])] {
        shown.invoke(view);
        let columns = shown.columns();
        assert!(near(columns[0], SUBJECT) && between(columns[1], SUBJECT, cover) && near(columns[2], cover), "{view:?} {columns:?}");
    }
    shown.invoke(CommandId::EdgeViewMask);
    let mask = shown.columns();
    assert!(near(mask[0], [255; 4]) && between(mask[1], [0; 4], [255; 4]) && near(mask[2], [0; 4]), "{mask:?}");
    shown.invoke(CommandId::EdgeViewOverlay);
    let overlay = shown.columns();
    assert!(!near(overlay[0], SUBJECT) && !near(overlay[1], SUBJECT) && near(overlay[2], SUBJECT), "{overlay:?}");
    shown.invoke(CommandId::EdgeViewOriginal);
    assert_eq!(shown.pixels(), original);
    shown.invoke(CommandId::EdgeRemoveFringe);
    shown.invoke(CommandId::ApplyTransform);
    let copied = shown.columns();
    assert!(copied.iter().zip(below).all(|(a, [r, g, b])| near(*a, [r, g, b, 255])), "{copied:?} != {below:?}");
    shown.invoke(CommandId::Undo);
    assert_eq!(shown.pixels(), original);
}

#[test]
fn black_and_white_show_a_see_through_layer_without_what_lies_behind_it() {
    let [r, g, b, _] = SUBJECT;
    let [mut one, mut other] = [BEHIND, [240, 20, 200, 255]].map(|behind| Shown::of([r, g, b, 128], behind));
    for shown in [&mut one, &mut other] { shown.invoke(CommandId::RefineEdge); }
    assert_ne!(one.columns()[0], other.columns()[0], "the layers below show through");
    for (view, cover) in [(CommandId::EdgeViewWhite, [255; 4]), (CommandId::EdgeViewBlack, [0, 0, 0, 255])] {
        for shown in [&mut one, &mut other] { shown.invoke(view); }
        let columns = one.columns();
        assert_eq!(one.pixels(), other.pixels(), "{view:?}");
        assert!(between(columns[0], SUBJECT, cover) && near(columns[2], cover), "{view:?} {columns:?}");
    }
}
