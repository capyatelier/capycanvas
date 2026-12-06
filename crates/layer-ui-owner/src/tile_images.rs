use crate::capy_app::{tile_image_key, tile_image_pool};
use crate::owner::OwnerSender;
use crate::owner_state::OwnerMsg;
use crate::worker::SerialWorker;
use ctk_runtime::state::CompMsg;
use layer_render::CanvasRenderer;
use layer_ui::UiSession;
use layer_ui_app::TileImage;
use std::collections::HashSet;
use std::sync::Arc;

pub(crate) struct TileImages {
    worker: SerialWorker,
    owner: OwnerSender,
    uploaded: HashSet<u64>,
}

impl TileImages {
    pub fn new(worker: SerialWorker, owner: OwnerSender) -> Self { Self { worker, owner, uploaded: HashSet::new() } }

    pub fn poll<R: CanvasRenderer>(&mut self, session: &UiSession<R>) {
        let mut shown: Vec<(TileImage, Arc<str>, u32)> = session.shown_paper_ids().into_iter()
            .map(|id| (TileImage::Paper, id, layer_core::paper::PREVIEW_SIZE as u32)).collect();
        if let Some(view) = session.state().brush_settings.as_ref() {
            if let Some(well) = &view.tip_well { shown.extend(well.tiles.iter().map(|tile| (TileImage::BrushTip, tile.id.clone(), well.preview_size))); }
            if let Some(well) = &view.texture_well { shown.extend(well.tiles.iter().map(|tile| (TileImage::BrushTexture, tile.preview_key.clone(), well.preview_size))); }
        }
        for (kind, id, side) in shown {
            let key = kind.key(&id);
            if self.uploaded.contains(&key) { continue; }
            let preview = match kind {
                TileImage::Paper => session.paper_preview(&id),
                TileImage::BrushTip => session.tip_preview(&id),
                TileImage::BrushTexture => session.texture_preview(&id),
            };
            let Some(preview) = preview.filter(|preview| preview.len() == (side * side) as usize) else { continue };
            let owner = self.owner.clone();
            let submitted = self.worker.submit(move || {
                let rgba = preview.iter().flat_map(|&value| match kind {
                    TileImage::BrushTip => [value; 4],
                    TileImage::Paper | TileImage::BrushTexture => [value, value, value, 255],
                }).collect();
                owner.send(OwnerMsg::TileImageReady(CompMsg::UploadTexture { key: tile_image_key(key), pool: tile_image_pool(), width: side, height: side, rgba }));
            });
            if submitted { self.uploaded.insert(key); }
        }
    }
}
