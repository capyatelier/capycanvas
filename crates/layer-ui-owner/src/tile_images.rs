use crate::capy_app::{tile_image_key, tile_image_pool};
use ctk_runtime::state::CompMsg;
use layer_render::CanvasRenderer;
use layer_ui::UiSession;
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct TileImages {
    uploaded: HashSet<u64>,
}

impl TileImages {
    pub fn poll<R: CanvasRenderer>(&mut self, session: &UiSession<R>) -> Vec<CompMsg> {
        let side = layer_core::paper::PREVIEW_SIZE as u32;
        session.shown_paper_ids().into_iter().filter(|id| self.uploaded.insert(ctk::hash_key(id.as_ref()))).filter_map(|id| {
            let preview = session.paper_preview(&id)?;
            let rgba = preview.iter().flat_map(|&gray| [gray, gray, gray, 255]).collect();
            Some(CompMsg::UploadTexture { key: tile_image_key(&id), pool: tile_image_pool(), width: side, height: side, rgba })
        }).collect()
    }
}
