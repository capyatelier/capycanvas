pub mod capybrushes;
pub mod classify;

use layer_core::MemoryBudget;
use layer_ui::brush_pack::{BrushArchiveManifest, MAX_BRUSH_JOB_BRUSHES};
use layer_ui::paper_library::{BrushAssetKind, BRUSH_ASSET_BYTES, BRUSH_ASSET_ENTRIES};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

pub use capybrushes::{read_capybrushes, write_capybrushes, ReadBrushArchive};
pub use classify::{classify_prefix, PrefixClass, WorkspaceFileKind};

pub const MAX_BRUSH_JOB_FILES: usize = 64;

#[derive(Clone, Debug)]
pub struct BrushJobBudget {
    pub max_bytes: u64, pub used_bytes: u64, pub max_brushes: usize, pub used_brushes: usize,
    pub max_assets: usize, pub used_assets: usize, pub max_files: usize, pub used_files: usize,
}

impl BrushJobBudget {
    pub fn for_process() -> Self {
        let cap = if cfg!(target_pointer_width = "32") { 256 << 20 } else { 512 << 20 };
        let ram = MemoryBudget::process().ram_limit_bytes();
        Self {
            max_bytes: if ram == 0 { cap } else { (ram / 2).clamp(64 << 20, cap) }, used_bytes: 0,
            max_brushes: MAX_BRUSH_JOB_BRUSHES, used_brushes: 0, max_assets: BRUSH_ASSET_ENTRIES, used_assets: 0,
            max_files: MAX_BRUSH_JOB_FILES, used_files: 0,
        }
    }
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self { self.max_bytes = max_bytes; self }
    pub fn charge_bytes(&mut self, bytes: u64) -> Result<(), String> {
        self.used_bytes = self.used_bytes.checked_add(bytes).filter(|&n| n <= self.max_bytes).ok_or("Brush import exceeds the memory budget")?;
        Ok(())
    }
    pub fn charge_file(&mut self) -> Result<(), String> {
        self.used_files = self.used_files.checked_add(1).filter(|&n| n <= self.max_files).ok_or("Too many brush files selected at once")?;
        Ok(())
    }
    pub fn charge_brushes(&mut self, count: usize) -> Result<(), String> {
        self.used_brushes = self.used_brushes.checked_add(count).filter(|&n| n <= self.max_brushes).ok_or("Brush import exceeds the maximum number of brushes")?;
        Ok(())
    }
    pub fn charge_assets(&mut self, count: usize, total_png_bytes: u64) -> Result<(), String> {
        let next = self.used_assets.saturating_add(count);
        if next > self.max_assets || total_png_bytes > BRUSH_ASSET_BYTES { return Err("Brush import exceeds brush asset capacity".into()); }
        self.used_assets = next;
        self.charge_bytes(total_png_bytes)
    }
}

pub fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Relaxed) { Err("Brush import was cancelled".into()) } else { Ok(()) }
}

#[derive(Clone, Debug)]
pub struct StagedBrushFile {
    pub source_name: String, pub manifest: BrushArchiveManifest, pub assets: BTreeMap<(BrushAssetKind, String), Vec<u8>>,
}
