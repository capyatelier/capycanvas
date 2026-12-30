use super::sqlite::{self, Table, Value};
use super::{
    BrushJobBudget, PictureNames, ReadBrushArchive, ReadBrushes, check_cancelled, ensure_folder_set, finish_import, flatten_aspect_rules, imported_brush, named,
    push_note, values,
};
use layer_ui::brush_library::SET_NAME_LIMIT;
use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, PackBrush};
use materials::{Material, Materials, pattern_keys};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use sub_tool::SubTool;

mod dynamics;
pub(super) mod materials;
pub(super) mod mixing;
mod sub_tool;
mod texture;

const MAX_FOLDER_DEPTH: usize = 32;
const DEFAULT_CSP_PPI: f64 = 350.0;

struct Reader<'a> { rest: &'a [u8] }

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self { Self { rest: bytes } }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(len)?;
        self.rest = tail;
        Some(head)
    }

    fn words<const WORDS: usize>(&mut self) -> Option<[u32; WORDS]> {
        let (words, _) = self.take(4 * WORDS)?.as_chunks::<4>();
        Some(std::array::from_fn(|i| u32::from_be_bytes(words[i])))
    }
}

struct ColIndex(HashMap<String, usize>);

impl ColIndex {
    fn new(t: &Table) -> Self {
        Self(t.columns.iter().enumerate().map(|(i, c)| (c.to_ascii_lowercase(), i)).collect())
    }
    fn get<'a>(&self, row: &'a [Value], lower_name: &str) -> Option<&'a Value> {
        row.get(*self.0.get(lower_name)?)
    }
}

pub(super) fn collect_ordered_nodes(db: &sqlite::Database<'_>, nodes: &Table) -> Vec<(usize, Vec<String>)> {
    let root_uuid = db.table("Manager")
        .and_then(|m| {
            let col = m.col("RootUuid")?;
            m.rows.first()?.get(col)?.as_blob().map(<[u8]>::to_vec)
        });
    let col_uuid = nodes.col("NodeUuid");
    let col_next = nodes.col("NodeNextUuid");
    let col_child = nodes.col("NodeFirstChildUuid");
    let col_vid = nodes.col("NodeVariantID");
    let col_name = nodes.col("NodeName");
    let mut by_uuid: HashMap<&[u8], usize> = HashMap::new();
    if let Some(cu) = col_uuid {
        for (idx, row) in nodes.rows.iter().enumerate() {
            if let Some(u) = row.get(cu).and_then(Value::as_blob).filter(|u| u.len() > 1) {
                by_uuid.insert(u, idx);
            }
        }
    }
    let mut ordered = Vec::with_capacity(nodes.rows.len());
    let mut seen = HashSet::new();
    if let Some(root) = root_uuid.as_deref().and_then(|u| by_uuid.get(u)).copied() {
        let mut stack: Vec<(usize, Vec<String>, bool)> = vec![(root, Vec::new(), true)];
        while let Some((idx, folder_path, is_root)) = stack.pop() {
            if !seen.insert(idx) { continue; }
            let row = &nodes.rows[idx];
            if let Some(next_idx) = col_next.and_then(|c| row.get(c)).and_then(Value::as_blob).filter(|u| u.len() > 1).and_then(|u| by_uuid.get(u)).copied() {
                stack.push((next_idx, folder_path.clone(), is_root));
            }
            let first_child = col_child.and_then(|c| row.get(c)).and_then(Value::as_blob).filter(|u| u.len() > 1).and_then(|u| by_uuid.get(u)).copied();
            let vid = col_vid.and_then(|c| row.get(c)).and_then(Value::as_int).unwrap_or(0);
            let name = col_name.and_then(|c| row.get(c)).and_then(Value::as_text).map(str::trim).unwrap_or("");
            if let Some(child_idx) = first_child {
                let mut child_path = folder_path.clone();
                if !is_root && vid == 0 && !name.is_empty() && child_path.len() < MAX_FOLDER_DEPTH {
                    let short: String = name.chars().take(SET_NAME_LIMIT).collect();
                    if !short.is_empty() { child_path.push(short); }
                }
                stack.push((child_idx, child_path, false));
            }
            ordered.push((idx, folder_path));
        }
    }
    for idx in 0..nodes.rows.len() {
        if seen.insert(idx) { ordered.push((idx, Vec::new())); }
    }
    ordered
}

#[derive(Clone, Copy, Default)]
struct Losses { missing_materials: bool, preview_tips: bool, scaled_down: bool, ribbon_colors: bool }

pub fn read_sut(
    bytes: &[u8],
    _source_name: &str,
    document_ppi: Option<f64>,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
) -> Result<ReadBrushArchive, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    budget.charge_bytes(bytes.len() as u64)?;
    let full_headroom = budget.max_bytes.saturating_sub(bytes.len() as u64);
    let db = sqlite::open(bytes).ok_or(BrushImportRefusal::Unreadable)?;
    let [nodes, variants, material_table] = ["Node", "Variant", "MaterialFile"].map(|name| db.table(name));
    let nodes = nodes.ok_or(BrushImportRefusal::DamagedFile)?;
    let ppi = document_ppi.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(DEFAULT_CSP_PPI);

    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    let mut materials = Materials::new(material_table.as_ref(), full_headroom, cancelled);
    let mut picture_names = PictureNames::new();
    let (mut imported, mut recipes) = (ReadBrushes::default(), Vec::new());
    let (mut notes, mut losses) = (Vec::new(), Losses::default());
    let mut sets_by_path = HashMap::new();
    let (mut skipped_non_brush, mut used_default_ppi, mut budget_truncated) = (0usize, false, false);

    let col_node_name = nodes.col("NodeName");
    let col_node_vid = nodes.col("NodeVariantID");
    let var_cols = variants.as_ref().map(ColIndex::new);
    let variants_by_id: HashMap<i64, usize> = variants.as_ref().map(|vt| {
        let mut map = HashMap::new();
        if let Some(col_id) = vt.col("VariantID") {
            for (i, r) in vt.rows.iter().enumerate() {
                if let Some(id) = r.get(col_id).and_then(Value::as_int) {
                    map.entry(id).or_insert(i);
                }
            }
        }
        map
    }).unwrap_or_default();

    for (row_idx, folder_path) in collect_ordered_nodes(&db, &nodes) {
        check_cancelled(cancelled)?;
        let row = &nodes.rows[row_idx];
        let Some(name) = col_node_name.and_then(|c| row.get(c)).and_then(Value::as_text).map(str::trim).filter(|n| !n.is_empty()) else { continue };
        let vid = col_node_vid.and_then(|c| row.get(c)).and_then(Value::as_int).unwrap_or(0);
        if vid == 0 { continue; }
        let (Some(vt), Some(columns), Some(&vr_idx)) = (variants.as_ref(), var_cols.as_ref(), variants_by_id.get(&vid)) else { continue };
        let row = &vt.rows[vr_idx];
        let sub_tool = SubTool { columns, row, px_per_mm: ppi / 25.4, used_millimetres: Cell::new(false) };
        if sub_tool.num("brushsize").is_none() {
            skipped_non_brush += 1;
            continue;
        }
        if budget.used_bytes >= budget.max_bytes {
            if manifest.brushes.is_empty() { return Err(BrushImportRefusal::MemoryBudget); }
            budget_truncated = true;
            break;
        }
        let losses_before = losses;
        let converted = sub_tool.read(&mut materials, budget, &mut losses).and_then(|read| {
            let mut brush = PackBrush { curves: read.curves, texture: Some(read.texture), ..imported_brush(name.to_string(), read.settings, read.tip) };
            let mut recipe = imported.convert_with(&mut brush, &materials.assets, &mut picture_names, budget, |snapshot| snapshot.wet_mix.mix_as_one |= read.mix_as_one)?;
            flatten_aspect_rules(&mut recipe);
            recipe.main.rules.extend(read.rules);
            Ok((brush, recipe, read.notes))
        });
        let (mut brush, mut recipe, brush_notes) = match converted {
            Ok(converted) => converted,
            Err(BrushImportRefusal::MemoryBudget) if !manifest.brushes.is_empty() => {
                losses = losses_before;
                budget_truncated = true;
                break;
            }
            Err(refusal) => return Err(refusal),
        };
        used_default_ppi |= document_ppi.is_none() && sub_tool.used_millimetres.get();
        for note in brush_notes { push_note(&mut notes, note); }
        budget.charge_brushes(1)?;
        brush.set = ensure_folder_set(&folder_path, &mut manifest.sets, &mut sets_by_path);
        if ["stamp_secondary_jitter", "stroke_secondary_jitter"].into_iter().any(|key| brush.settings.contains_key(key)) {
            recipe.main.settings.insert("classic_second_color_mix", layer_core::recipe::table::Value::Switch(true));
        }
        let pictures = ["brushpatternimagearray", "textureimage", "dualpatternimagearray", "dualtextureimage"].into_iter().filter_map(|column| sub_tool.blob(column)).flat_map(pattern_keys);
        recipe.source = named("clip_studio", values::of_row(vt, row), pictures);
        recipes.push(recipe);
        manifest.brushes.push(brush);
    }

    if skipped_non_brush > 0 {
        push_note(&mut notes, BrushImportNote::SutSkippedNonBrushes { count: skipped_non_brush });
    }
    for (lost, note) in [
        (losses.missing_materials, BrushImportNote::SutMissingMaterials),
        (used_default_ppi, BrushImportNote::SutPhysicalSizeDefaultPpi),
        (losses.preview_tips, BrushImportNote::SutPreviewTips),
        (losses.scaled_down, BrushImportNote::TipsScaledDown),
        (losses.ribbon_colors, BrushImportNote::SutRibbonColorLeftOff),
        (budget_truncated, BrushImportNote::ProcreateMemoryBudgetPartial { count: manifest.brushes.len() }),
    ] {
        if lost { push_note(&mut notes, note); }
    }
    let headroom = budget.max_bytes.saturating_sub(budget.used_bytes);
    imported.add_with_originals(recipes, &mut manifest, budget, |id| Material::find(material_table.as_ref()?, id).original(headroom, cancelled));
    check_cancelled(cancelled)?;
    if manifest.brushes.is_empty() {
        return Err(BrushImportRefusal::NoImportableBrushes);
    }
    finish_import(manifest, materials.assets, notes, imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn be_words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    #[test]
    fn reader_takes_big_endian_words_and_leaves_short_tails_unread() {
        let bytes = [0, 0, 0, 12, 0xff, 0xff, 0xff, 0xfe, 1, 2];
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.words(), Some([12, 0xffff_fffe]));
        assert_eq!(reader.words::<1>(), None);
        assert_eq!(reader.rest, [1, 2]);
        assert_eq!(reader.take(3), None);
        assert_eq!(reader.take(2), Some([1u8, 2].as_slice()));
        assert_eq!(reader.words::<0>(), Some([]));
    }
}
