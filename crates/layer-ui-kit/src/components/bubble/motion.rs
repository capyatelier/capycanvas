use std::collections::HashMap;
use std::time::Duration;

use ctk::style::{RetainedTweens, StyleTweens};
use ctk::{AnimProp, Curve, Transition, hash_key};
use layer_ui::{BeadPlacement, BubbleBead, BubblePresentation, BubbleRing, BubbleRingGeometry, ChooserItem, ChooserKind};

const HALO_IN_MS: u64 = 160;
const HALO_OUT_MS: u64 = 120;
const ITEM_IN_MS: u64 = 180;
const ITEM_OUT_MS: u64 = 120;
const BEAD_TWEEN_MS: u64 = 220;
const UNFOLD_MS: u64 = 200;
const FOLD_MS: u64 = 150;
const FACE_IN_MS: u64 = 180;

fn eased(ms: u64, delay_ms: u64) -> Transition {
    Transition { delay: Duration::from_millis(delay_ms), ..Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_millis(ms)) }
}

type Beads = Vec<(BubbleBead, Option<[f32; 4]>)>;

#[derive(Clone, Debug, Default)]
struct Retained {
    rings: Vec<(BubbleRing, BubbleRingGeometry)>,
    chooser: Vec<(ChooserItem, u64)>,
    beads: Beads,
    tween_from: Beads,
    diameter: f32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct BubbleMotions {
    retained: HashMap<u32, Retained>,
    halo: RetainedTweens<u32, f32>,
    items: RetainedTweens<(u32, u64), f32>,
    beads: StyleTweens<u32, f32>,
    card: RetainedTweens<u32, f32>,
    face: RetainedTweens<u32, f32>,
    now_ns: u64,
}

pub struct BubbleMotionFrame<'a> {
    pub halo: f32,
    pub rings: Vec<(&'a BubbleRing, &'a BubbleRingGeometry)>,
    pub rings_live: bool,
    pub items: Vec<(&'a ChooserItem, f32)>,
    pub items_live: bool,
    pub beads: Vec<(&'a BubbleBead, BeadPlacement, Option<[f32; 4]>)>,
    pub card: f32,
}

impl<'a> BubbleMotionFrame<'a> {
    pub fn still(bubble: &'a BubblePresentation) -> Self {
        Self {
            halo: 1., rings: bubble.view.rings.iter().zip(&bubble.rings).collect(), rings_live: true,
            items: bubble.view.chooser.iter().map(|item| (item, 1.)).collect(), items_live: true,
            beads: current_beads(bubble).map(|(bead, color)| (bead, bead.placement, color)).collect(), card: 1.,
        }
    }
}

fn current_beads(bubble: &BubblePresentation) -> impl Iterator<Item = (&BubbleBead, Option<[f32; 4]>)> {
    bubble.view.beads.iter().zip(bubble.bead_colors.iter().copied().chain(std::iter::repeat(None)))
}

fn item_key(item: &ChooserItem) -> u64 { hash_key((&item.label, item.icon, item.preview)) }

fn tweened<'a>(from: &'a Beads, to: impl Iterator<Item = (&'a BubbleBead, Option<[f32; 4]>)>, t: f32)
    -> Vec<(&'a BubbleBead, BeadPlacement, Option<[f32; 4]>)> {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let mut out: Vec<_> = to.map(|(bead, color)| {
        let end = bead.placement;
        let start = from.iter().find(|(f, _)| f.placement.bead == end.bead).map_or(BeadPlacement { alpha: 0., ..end }, |(f, _)| f.placement);
        (bead, BeadPlacement { center: [lerp(start.center[0], end.center[0]), lerp(start.center[1], end.center[1])],
            size: lerp(start.size, end.size), alpha: lerp(start.alpha, end.alpha), ..end }, color)
    }).collect();
    let leaving = from.iter().filter(|(f, _)| !out.iter().any(|(bead, _, _)| bead.placement.bead == f.placement.bead));
    out.extend(leaving.map(|(f, color)| (f, BeadPlacement { alpha: f.placement.alpha * (1. - t), ..f.placement }, *color)).collect::<Vec<_>>());
    out
}

impl BubbleMotions {
    pub(super) fn step(&mut self, bubbles: &[BubblePresentation], turning: Option<u32>, now_ns: u64, reduced: bool) {
        self.now_ns = now_ns;
        let live = |id: &u32| bubbles.iter().any(|b| b.view.id == *id);
        self.retained.retain(|id, _| live(id));
        for tweens in [&mut self.halo, &mut self.card, &mut self.face] { tweens.retain(live); }
        self.items.retain(|(id, _)| live(id));
        for bubble in bubbles {
            let (id, view) = (bubble.view.id, &bubble.view);
            let fresh = !self.retained.contains_key(&id);
            let retained = self.retained.entry(id).or_default();
            let open = !view.rings.is_empty();
            if open { retained.rings = view.rings.iter().cloned().zip(bubble.rings.iter().cloned()).collect(); }
            self.halo.set_target(id, f32::from(u8::from(open)), f32::from(u8::from(open && fresh)),
                eased(if open { HALO_IN_MS } else { HALO_OUT_MS }, 0), now_ns, reduced);
            let card = view.card.is_some();
            self.card.set_target(id, f32::from(u8::from(card)), f32::from(u8::from(card && fresh)), eased(if card { UNFOLD_MS } else { FOLD_MS }, 0), now_ns, reduced);
            self.face.set_target(id, f32::from(u8::from(!card)), f32::from(u8::from(!card && fresh)), eased(if card { 0 } else { FACE_IN_MS }, 0), now_ns, reduced);
            if view.chooser.is_empty() {
                for (_, key) in &retained.chooser { self.items.set_target((id, *key), 0., 1., eased(ITEM_OUT_MS, 0), now_ns, reduced); }
            } else {
                let mut stagger = 0;
                let chooser: Vec<_> = view.chooser.iter().map(|item| (item.clone(), item_key(item))).collect();
                for (item, key) in &chooser {
                    let new = !fresh && !retained.chooser.iter().any(|(_, old)| old == key);
                    self.items.set_target((id, *key), 1., f32::from(u8::from(!new)), eased(ITEM_IN_MS, stagger), now_ns, reduced);
                    if new { stagger += if item.kind == ChooserKind::Brush { 16 } else { 14 }; }
                }
                self.items.retain(|(owner, key)| *owner != id || chooser.iter().any(|(_, k)| k == key));
                retained.chooser = chooser;
            }
            let moved = !retained.beads.iter().map(|(b, _)| b.placement).eq(view.beads.iter().map(|b| b.placement));
            if moved && !fresh && retained.diameter == view.diameter && turning != Some(id) {
                let t = self.beads.sample(&id, 1., now_ns);
                retained.tween_from = tweened(&retained.tween_from, retained.beads.iter().map(|(b, c)| (b, *c)), t)
                    .into_iter().map(|(bead, placement, color)| (BubbleBead { placement, ..bead.clone() }, color)).collect();
                self.beads.start(id, 0., 1., eased(BEAD_TWEEN_MS, 0), now_ns, reduced);
            } else if moved {
                self.beads.remove(&id);
            }
            if moved { retained.beads = current_beads(bubble).map(|(b, c)| (b.clone(), c)).collect(); }
            retained.diameter = view.diameter;
        }
        for tweens in [&mut self.halo, &mut self.card, &mut self.face] { tweens.step(now_ns); }
        self.items.step(now_ns);
        self.beads.step(now_ns);
        for (id, retained) in &mut self.retained {
            if self.halo.target(id) == Some(0.) && self.halo.active().all(|active| active != id) { retained.rings.clear(); }
            if bubbles.iter().any(|b| b.view.id == *id && b.view.chooser.is_empty())
                && retained.chooser.iter().all(|(_, key)| self.items.sample(&(*id, *key), 0.) <= 0.) {
                self.items.retain(|(owner, _)| owner != id);
                retained.chooser.clear();
            }
        }
    }

    pub(super) fn active(&self) -> impl Iterator<Item = u32> + '_ {
        self.halo.active().chain(self.card.active()).chain(self.face.active()).copied()
            .chain(self.items.active().map(|(id, _)| *id)).chain(self.beads.keys().copied())
    }

    pub(super) fn face(&self, id: u32) -> f32 { self.face.sample(&id, 1.) }

    pub(super) fn frame<'a>(&'a self, bubble: &'a BubblePresentation) -> BubbleMotionFrame<'a> {
        let now_ns = self.now_ns;
        let (id, view) = (bubble.view.id, &bubble.view);
        let Some(retained) = self.retained.get(&id) else { return BubbleMotionFrame::still(bubble) };
        let halo = self.halo.sample(&id, 1.);
        let rings_live = !view.rings.is_empty();
        let rings = if rings_live { view.rings.iter().zip(&bubble.rings).collect() }
            else { retained.rings.iter().map(|(ring, geometry)| (ring, geometry)).collect() };
        let items_live = !view.chooser.is_empty();
        let items = if items_live {
            view.chooser.iter().map(|item| (item, self.items.sample(&(id, item_key(item)), 1.))).collect()
        } else {
            retained.chooser.iter().map(|(item, key)| (item, self.items.sample(&(id, *key), 0.))).collect()
        };
        let beads = match self.beads.contains_key(&id) {
            true => tweened(&retained.tween_from, current_beads(bubble), self.beads.sample(&id, 1., now_ns)),
            false => current_beads(bubble).map(|(bead, color)| (bead, bead.placement, color)).collect(),
        };
        BubbleMotionFrame { halo, rings, rings_live, items, items_live, beads, card: self.card.sample(&id, 1.) }
    }
}
