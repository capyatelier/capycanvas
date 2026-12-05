use crate::capy_app::{CapyUiEvent, CapyUiMsg, filter_preview_key, filter_preview_pool};
use crate::owner::OwnerSender;
use crate::pixel_work::{PixelWorker, premultiply_rgba8};
use crate::owner_state::{DecodedFilterPreview, FilterPreviewDemand, OwnerMsg};
use ctk_runtime::state::{CompMsg, Delivery, UiMsg};
use layer_canvas_host::display_color::ViewColor;
use layer_core::color::RgbSpace;
use layer_render::{CanvasRenderer, FilterPreviewImage};
use layer_ui::{FilterPreviewCache, UiSession};
use std::collections::HashSet;
use std::sync::{Arc, mpsc};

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

fn split_atlas(atlas: FilterPreviewImage, space: RgbSpace) -> Vec<DecodedFilterPreview> {
    let height = atlas.image.height / atlas.filters.len().max(1) as u32;
    let row_bytes = atlas.image.stride as usize * height as usize;
    if row_bytes == 0 { return Vec::new(); }
    let transform = (space != RgbSpace::Srgb).then(|| space.linear_transform(RgbSpace::Srgb));
    atlas.filters.into_iter().zip(atlas.image.bytes.chunks_exact(row_bytes))
        .map(|(id, rgba)| {
            let mut rgba = rgba.to_vec();
            if let Some(matrix) = transform {
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    let linear = [pixel[0], pixel[1], pixel[2]].map(|v| space.decode(f64::from(v) / 255.));
                    let encoded = layer_core::color::rgb::apply(matrix, linear)
                        .map(|v| (RgbSpace::Srgb.encode(v).clamp(0., 1.) * 255.).round() as u8);
                    pixel[..3].copy_from_slice(&encoded);
                }
            }
            premultiply_rgba8(&mut rgba);
            DecodedFilterPreview { id, extent: [atlas.image.width, height], rgba }
        }).collect()
}

pub(crate) struct FilterPreviewUpload {
    owner: OwnerSender,
    worker: PixelWorker,
    demand: FilterPreviewDemand,
    key: Option<String>,
    revision: u64,
    retained: Vec<Arc<str>>,
    bundled_pending: HashSet<Arc<str>>,
    custom_pending: HashSet<Arc<str>>,
    decoding_bundled: bool,
    decoding_custom: Option<u64>,
    deadline: Option<u64>,
    paused: bool,
    view_color: Option<ViewColor>,
}

impl FilterPreviewUpload {
    pub fn new(owner: OwnerSender, worker: PixelWorker) -> Self {
        Self {
            owner, worker, demand: FilterPreviewDemand::default(), key: None, revision: 0,
            retained: Vec::new(), bundled_pending: HashSet::new(),
            custom_pending: HashSet::new(), decoding_bundled: false, decoding_custom: None,
            deadline: None, paused: false, view_color: None,
        }
    }

    pub fn reset(&mut self, now_ns: u64) {
        self.key = None;
        self.revision = self.revision.wrapping_add(1).max(1);
        self.retained.clear();
        self.custom_pending.clear();
        self.demand.cache_key = None;
        self.demand.cached_custom.clear();
        self.deadline = Some(now_ns);
    }

    pub fn set_demand(&mut self, demand: FilterPreviewDemand, now_ns: u64) {
        self.custom_pending.retain(|id| !demand.cached_custom.contains(id) && demand.visible.contains(id));
        self.bundled_pending.retain(|id| !demand.cached_bundled.contains(id) && demand.visible.contains(id));
        self.demand = demand;
        self.deadline = Some(now_ns);
    }

    pub fn observe_view_color<R: CanvasRenderer>(&mut self, session: &mut UiSession<R>, color: ViewColor, now_ns: u64) {
        if self.demand.visible.is_empty() { return; }
        if self.view_color.replace(color).is_some_and(|previous| previous != color) {
            session.reset_filter_previews();
            self.reset(now_ns);
        }
    }

    pub fn deadline(&self) -> Option<u64> { self.deadline }

    pub fn poll<R: CanvasRenderer>(
        &mut self, session: &mut UiSession<R>, ui: &mpsc::Sender<CapyUiMsg>,
        now_ns: u64, period_ns: u64,
    ) {
        let visible = !self.demand.visible.is_empty();
        if self.deadline.is_none() && !self.paused { return; }
        let idle = session.filter_previews_idle();
        let changed_pause = visible && self.paused == idle;
        self.paused = !idle && visible;
        if !changed_pause && self.deadline.is_none_or(|d| d > now_ns) { return; }
        self.deadline = None;

        if idle && visible && !self.decoding_bundled {
            let missing: Vec<_> = self.demand.visible.iter().filter(|id| {
                !self.demand.cached_bundled.contains(id)
                    && !self.bundled_pending.contains(*id)
                    && session.state().adjustments.iter().any(|choice| choice.id.as_ref() == id.as_ref() && choice.bundled_preview)
            }).take(8).cloned().collect();
            if !missing.is_empty() {
                self.decoding_bundled = true;
                self.bundled_pending.extend(missing.iter().cloned());
                let owner = self.owner.clone();
                let _ = self.worker.submit(move || {
                    owner.send(OwnerMsg::DecodedFilterPreviews { revision: None, rows: decode_bundled(missing) });
                });
            }
        }

        if visible && (!self.custom_pending.is_empty() || self.decoding_custom.is_some()) { return; }
        let cache = FilterPreviewCache {
            key: self.demand.cache_key.clone(),
            rows: self.demand.cached_custom.clone(),
        };
        let Ok(update) = session.poll_filter_previews(now_ns, self.demand.visible.clone(), cache) else { return };
        let status = update.status;
        let key_changed = self.key.as_ref() != Some(&status.key);
        if key_changed {
            self.revision = self.revision.wrapping_add(1).max(1);
            self.key = Some(status.key.clone());
            self.custom_pending.clear();
        }
        if key_changed || self.retained != status.retained {
            self.retained = status.retained;
            let _ = ui.send(UiMsg::App(CapyUiEvent::FilterPreviewStatus {
                key: status.key, revision: self.revision, retained: self.retained.clone(),
            }, Delivery::BeforeRender));
        }
        if let Some(atlas) = update.image {
            self.custom_pending.extend(atlas.filters.iter().cloned());
            let owner = self.owner.clone();
            let revision = self.revision;
            self.decoding_custom = Some(revision);
            let space = self.view_color.map_or(RgbSpace::Srgb, ViewColor::space);
            let _ = self.worker.submit(move || {
                owner.send(OwnerMsg::DecodedFilterPreviews { revision: Some(revision), rows: split_atlas(atlas, space) });
            });
        }
        let missing_custom = self.demand.visible.iter().any(|id| {
            !self.retained.contains(id) && session.state().adjustments.iter()
                .any(|choice| choice.id == *id && !choice.bundled_preview)
        });
        if visible && idle && self.custom_pending.is_empty() && (status.pending || missing_custom) {
            let delay = if status.wait_ms == 0 { period_ns.max(1_000_000) } else { u64::from(status.wait_ms) * 1_000_000 };
            self.deadline = Some(now_ns.saturating_add(delay));
        }
    }

    pub fn decoded(&mut self, revision: Option<u64>, rows: Vec<DecodedFilterPreview>, now_ns: u64) -> Vec<CompMsg> {
        if revision.is_none() {
            self.decoding_bundled = false;
        } else {
            if self.decoding_custom == revision { self.decoding_custom = None; }
            if revision != Some(self.revision) {
                self.deadline = Some(now_ns);
                return Vec::new();
            }
        }
        self.deadline = Some(now_ns);
        rows.into_iter().filter_map(|row| {
            if !self.demand.visible.contains(&row.id) {
                if revision.is_some() { self.custom_pending.remove(&row.id); }
                else { self.bundled_pending.remove(&row.id); }
                return None;
            }
            Some(CompMsg::UploadTexture {
                key: filter_preview_key(&row.id, revision), pool: filter_preview_pool(),
                width: row.extent[0], height: row.extent[1], rgba: row.rgba,
            })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_preview_atlas_converts_straight_color_before_premultiplying_for_upload() {
        let straight = [200, 150, 50, 87];
        for space in [RgbSpace::Srgb, RgbSpace::DisplayP3] {
            let atlas = FilterPreviewImage {
                image: layer_render::ReadbackImage { request_id: 1, width: 1, height: 1, stride: 4, bytes: straight.to_vec() },
                filters: vec![Arc::from("custom:test")],
            };
            let rows = split_atlas(atlas, space);
            let expected = space.convert(RgbSpace::Srgb, [200., 150., 50.].map(|v| v / 255.))
                .map(|channel| {
                    let encoded = (channel.clamp(0., 1.) * 255.).round();
                    (encoded * f64::from(straight[3]) / 255.).round() as u8
                });
            assert_eq!(rows[0].rgba, [expected[0], expected[1], expected[2], straight[3]], "{space:?}");
        }
    }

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
