use crate::capy_app::{filter_preview_key, filter_preview_pool};
use crate::owner::OwnerSender;
use crate::owner_state::{DecodedFilterPreview, FilterPreviewDemand, OwnerMsg};
use crate::pixel_work::premultiply_rgba8;
use ctk_runtime::platform::JobLane;
use ctk_runtime::state::CompMsg;
use layer_render::CanvasRenderer;
use layer_ui::UiSession;
use std::collections::HashSet;
use std::sync::Arc;

fn bundled_bytes(id: &str) -> Option<&'static [u8]> {
    let swatches: &[(&str, &'static [u8])] = include!(concat!(env!("OUT_DIR"), "/filter_swatches.rs"));
    swatches.iter().find_map(|(filter, bytes)| (*filter == id).then_some(*bytes))
}

fn decode_bundled(ids: Vec<Arc<str>>) -> Vec<DecodedFilterPreview> {
    ids.into_iter().filter_map(|id| {
        let (extent, mut rgba) = layer_color::photo::decode_rgba8_webp(bundled_bytes(&id)?).ok()?;
        premultiply_rgba8(&mut rgba);
        Some(DecodedFilterPreview { id, extent, rgba })
    }).collect()
}

pub(crate) struct FilterPreviewUpload {
    owner: OwnerSender,
    worker: JobLane,
    demand: FilterPreviewDemand,
    pending: HashSet<Arc<str>>,
    decoding: bool,
    deadline: Option<u64>,
    paused: bool,
}

impl FilterPreviewUpload {
    pub fn new(owner: OwnerSender, worker: JobLane) -> Self {
        Self { owner, worker, demand: FilterPreviewDemand::default(), pending: HashSet::new(), decoding: false, deadline: None, paused: false }
    }

    pub fn set_demand(&mut self, demand: FilterPreviewDemand, now_ns: u64) {
        self.pending.retain(|id| !demand.cached.contains(id) && demand.visible.contains(id));
        self.demand = demand;
        self.deadline = Some(now_ns);
    }

    pub fn deadline(&self) -> Option<u64> { self.deadline }

    pub fn poll<R: CanvasRenderer>(&mut self, session: &UiSession<R>, now_ns: u64) {
        let visible = !self.demand.visible.is_empty();
        if self.deadline.is_none() && !self.paused { return; }
        let idle = session.filter_previews_idle();
        let changed_pause = visible && self.paused == idle;
        self.paused = !idle && visible;
        if !changed_pause && self.deadline.is_none_or(|d| d > now_ns) { return; }
        self.deadline = None;
        if !idle || !visible || self.decoding { return; }
        let missing: Vec<_> = self.demand.visible.iter()
            .filter(|id| !self.demand.cached.contains(id) && !self.pending.contains(*id))
            .take(8).cloned().collect();
        if missing.is_empty() { return; }
        self.decoding = true;
        self.pending.extend(missing.iter().cloned());
        let owner = self.owner.clone();
        let _ = self.worker.run(move || {
            owner.send(OwnerMsg::DecodedFilterPreviews { rows: decode_bundled(missing) });
        });
    }

    pub fn decoded(&mut self, rows: Vec<DecodedFilterPreview>, now_ns: u64) -> Vec<CompMsg> {
        self.decoding = false;
        self.deadline = Some(now_ns);
        rows.into_iter().filter_map(|row| {
            if !self.demand.visible.contains(&row.id) {
                self.pending.remove(&row.id);
                return None;
            }
            Some(CompMsg::UploadTexture {
                key: filter_preview_key(&row.id), pool: filter_preview_pool(),
                width: row.extent[0], height: row.extent[1], rgba: row.rgba,
            })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_filter_upload_matches_the_shipped_preview_at_every_alpha() {
        let id = "curves";
        let rows = decode_bundled(vec![Arc::from(id)]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].extent, layer_render::FILTER_PREVIEW_SIZE);
        let (_, straight) = layer_color::photo::decode_rgba8_webp(bundled_bytes(id).unwrap()).unwrap();
        assert_eq!(rows[0].rgba.len(), straight.len());
        let pixels = straight.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| (1..255).contains(&p[3])));
        for (actual, &[r, g, b, a]) in rows[0].rgba.as_chunks::<4>().0.iter().zip(pixels) {
            let channel = |v| (f32::from(v) * f32::from(a) / 255.).round() as u8;
            assert_eq!(*actual, [channel(r), channel(g), channel(b), a]);
        }
    }
}
