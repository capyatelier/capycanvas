use crate::capy_app::{tile_image_key, tile_image_pool};
use crate::owner::OwnerSender;
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::JobLane;
use ctk_runtime::state::CompMsg;
use layer_render::CanvasRenderer;
use layer_ui::paper_library::TilePixels;
use layer_ui::UiSession;
use layer_ui_app::{TileImage, TileImageRequest};

pub(crate) struct TileImages {
    worker: JobLane,
    owner: OwnerSender,
    waiting: Vec<TileImageRequest>,
}

impl TileImages {
    pub fn new(worker: JobLane, owner: OwnerSender) -> Self {
        Self { worker, owner, waiting: Vec::new() }
    }

    pub fn retry<R: CanvasRenderer>(&mut self, session: &UiSession<R>) {
        if !self.waiting.is_empty() {
            let waiting = std::mem::take(&mut self.waiting);
            self.request(session, waiting);
        }
    }

    pub fn request<R: CanvasRenderer>(&mut self, session: &UiSession<R>, requests: Vec<TileImageRequest>) {
        for req in requests {
            let key = req.key();
            let preview = match req.kind {
                TileImage::BrushModes => {
                    let owner = self.owner.clone();
                    self.worker.run(move || send(&owner, &req, &layer_ui::BrushModePicture::draw_sheet(&req.id)));
                    continue;
                }
                TileImage::Paper => session.paper_preview(&req.id).map(TilePixels::Shared),
                TileImage::BrushTip => session.tip_preview(&req.id),
                TileImage::BrushTexture => session.texture_preview(&req.id).map(TilePixels::Shared),
            };
            let Some(preview) = preview.filter(|preview| preview.len() == (req.side * req.side) as usize) else {
                self.waiting.retain(|waiting| waiting.key() != key);
                self.waiting.push(req);
                continue;
            };
            let owner = self.owner.clone();
            self.worker.run(move || send(&owner, &req, &preview));
        }
    }
}

fn send(owner: &OwnerSender, req: &TileImageRequest, preview: &[u8]) {
    let rgba = preview.iter().flat_map(|&value| match req.kind {
        TileImage::BrushTip | TileImage::BrushModes => [value; 4],
        TileImage::Paper | TileImage::BrushTexture => [value, value, value, 255],
    }).collect();
    owner.send(OwnerMsg::TileImageReady(CompMsg::UploadTexture { key: tile_image_key(req.key()), pool: tile_image_pool(), width: req.side, height: req.side, rgba }));
}
