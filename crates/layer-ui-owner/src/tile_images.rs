use crate::capy_app::{tile_image_key, tile_image_pool};
use crate::owner::OwnerSender;
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::JobLane;
use ctk_runtime::state::CompMsg;
use layer_core::tip_masks::{PictureKind, TIP_PREVIEW_SIZE, TipPicture, preview_kind};
use layer_render::CanvasRenderer;
use layer_ui::paper_library::{TilePixels, TilePreview, tile_preview_base};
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
            let source = match req.kind {
                TileImage::BrushModes => {
                    let owner = self.owner.clone();
                    self.worker.run(move || send_pixels(&owner, &req, &layer_ui::BrushModePicture::draw_sheet(&req.id), false));
                    continue;
                }
                TileImage::Paper => session.paper_preview(&req.id).map(|p| TilePreview::Pixels(TilePixels::Shared(p))),
                TileImage::BrushTip => session.tip_tile_preview(&req.id),
                TileImage::BrushTexture => session.texture_tile_preview(&req.id),
            };
            let pixels = (req.side * req.side) as usize;
            let ready = match source {
                Some(TilePreview::Pixels(ref data))
                    if data.len() == pixels
                        || (req.side == TIP_PREVIEW_SIZE && preview_kind(data.len()).is_some()) =>
                {
                    source
                }
                Some(TilePreview::Picture(_)) if req.side == TIP_PREVIEW_SIZE => source,
                _ => None,
            };
            let Some(ready) = ready else {
                self.waiting.retain(|waiting| waiting.key() != key);
                self.waiting.push(req);
                continue;
            };
            let (_, color) = tile_preview_base(&req.id);
            let owner = self.owner.clone();
            self.worker.run(move || match ready {
                TilePreview::Pixels(data) => send_pixels(&owner, &req, &data, color),
                TilePreview::Picture((kind, width, height, data)) => {
                    let preview = TipPicture { kind, width, height, pixels: data.to_vec() }.preview_pixels();
                    send_pixels(&owner, &req, &preview, color);
                }
            });
        }
    }
}

fn premul(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

fn send_pixels(owner: &OwnerSender, req: &TileImageRequest, preview: &[u8], color: bool) {
    let pixels = (req.side * req.side) as usize;
    let kind = if preview.len() == pixels {
        PictureKind::Gray
    } else if req.side == TIP_PREVIEW_SIZE {
        preview_kind(preview.len()).unwrap_or(PictureKind::Gray)
    } else {
        PictureKind::Gray
    };
    let rgba: Vec<u8> = if kind == PictureKind::Rgba && color {
        preview.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [premul(r, a), premul(g, a), premul(b, a), a]).collect()
    } else {
        let ch = kind.channels();
        preview.chunks_exact(ch).flat_map(|px| {
            let value = px[ch - 1];
            match req.kind {
                TileImage::BrushTip | TileImage::BrushModes => [value; 4],
                TileImage::Paper | TileImage::BrushTexture => [value, value, value, 255],
            }
        }).collect()
    };
    owner.send(OwnerMsg::TileImageReady(CompMsg::UploadTexture { key: tile_image_key(req.key()), pool: tile_image_pool(), width: req.side, height: req.side, rgba }));
}
