use super::{coarse::{CoarsePhase, COARSE_SLOTS, COARSE_TILE}, slot_copy, CellPitch, Grain, Pipelines, WetLayer};
use crate::{submission::CommandEncoder, GpuRasterError, PipelineDevice};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Fields {
    dryness: super::Dryness,
    extent: [u32; 2],
    paper: wgpu::TextureView,
    grain: Grain,
    pipelines: Arc<Pipelines>,
    pub(super) tiles: Vec<[u32; 2]>,
    coarse: Vec<[u32; 2]>,
    phase: CoarsePhase,
    hold_dirty: bool,
    data: wgpu::Buffer,
}

impl Fields {
    fn aligned_row(side: u32, block_bytes: u32) -> u32 {
        (side * block_bytes).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
    }
    fn size(fine: usize, coarse: usize, pitch: CellPitch) -> u64 {
        let side = pitch.slot_cells();
        let fine_tile: u64 = [16, 16, 16, 4, 8, 4].into_iter()
            .map(|bpp| u64::from(Self::aligned_row(side, bpp) * side))
            .sum();
        fine as u64 * fine_tile + coarse as u64 * u64::from(Self::aligned_row(COARSE_TILE, 16) * COARSE_TILE)
    }
    pub(super) fn bytes(layer: &WetLayer) -> u64 {
        Self::size(layer.tiles.len(), layer.coarse.tile_count(), layer.pitch())
    }
    pub(super) fn capture(layer: &WetLayer, encoder: &mut CommandEncoder) -> Self {
        let data = layer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor history"), size: Self::bytes(layer),
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let fields = Self { pipelines: layer.pipelines.clone(), dryness: layer.dryness.clone(), extent: layer.extent, paper: layer.paper.clone(), grain: layer.grain,
            tiles: layer.occupants.iter().flatten().copied().collect(), coarse: layer.coarse.slot_order(),
            phase: layer.coarse.phase(), hold_dirty: layer.hold_dirty, data };
        fields.copy(layer, |texture, buffer, size| encoder.copy_texture_to_buffer(texture, buffer, size));
        fields
    }
    pub(super) fn extent(&self) -> [u32; 2] { self.extent }
    pub(super) fn working_bytes(&self) -> u64 { WetLayer::atlas_bytes(self.extent, &self.tiles, self.pipelines.pitch()) }
    pub(super) fn restore(&self, device: &PipelineDevice, encoder: &mut CommandEncoder, capacity: &[[u32; 2]]) -> Result<WetLayer, GpuRasterError> {
        let mut layer = WetLayer::new_for_tiles(device, self.pipelines.clone(), self.paper.clone(), self.grain, self.extent, capacity)?;
        for &tile in &self.coarse {
            layer.coarse.allocate_coarse_tile(device, encoder, &layer.zeros, tile).ok_or(GpuRasterError::StrokeMemory)?;
        }
        layer.allocate_batch(encoder, &self.tiles).ok_or(GpuRasterError::StrokeMemory)?;
        layer.coarse.set_phase(self.phase.clone());
        layer.coarse.mark_dirty();
        layer.hold_dirty = self.hold_dirty;
        layer.dryness = self.dryness.clone();
        layer.dryness.resize(layer.occupants.len());
        layer.dryness.taken = None;
        layer.dryness.mirrored.fill(false);
        self.copy(&layer, |texture, buffer, size| encoder.copy_buffer_to_texture(buffer, texture, size));
        layer.mark_water_masks_high(encoder);
        Ok(layer)
    }
    fn copy(&self, layer: &WetLayer, mut transfer: impl FnMut(wgpu::TexelCopyTextureInfo<'_>, wgpu::TexelCopyBufferInfo<'_>, wgpu::Extent3d)) {
        let pitch = self.pipelines.pitch();
        let side = pitch.slot_cells();
        let mut offset = 0;
        let mut plane = |texture: wgpu::TexelCopyTextureInfo<'_>, side: u32| {
            let row = Self::aligned_row(side, texture.texture.format().block_copy_size(None).unwrap());
            let layout = wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(row), rows_per_image: None };
            transfer(texture, wgpu::TexelCopyBufferInfo { buffer: &self.data, layout },
                wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 });
            offset += u64::from(row * side);
        };
        let fields = &layer.atlas.fields[layer.parity];
        for tile in &self.tiles {
            let slot = layer.tiles[tile];
            for field in [&fields.state, &fields.pops, &fields.deposit, &layer.atlas.fields[layer.word_parity].words, &layer.atlas.dry_cov, &layer.atlas.hold] {
                plane(slot_copy(&field.texture, slot, pitch), side);
            }
        }
        for &tile in &self.coarse {
            let slot = layer.coarse.tile_slot(tile).unwrap();
            let origin = wgpu::Origin3d { x: slot % COARSE_SLOTS * COARSE_TILE, y: slot / COARSE_SLOTS * COARSE_TILE, z: 0 };
            plane(wgpu::TexelCopyTextureInfo { origin, ..layer.coarse.u_texture().as_image_copy() }, COARSE_TILE);
        }
        debug_assert_eq!(offset, self.data.size());
    }
}
