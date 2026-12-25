use crate::brush_settings::{BrushFields, BrushValues, rebase_brush_onto};
use crate::tool_settings::{StrokeUse, every_id, is_second_tip_setting, settle_for, value};
use crate::tools::{OwnBrush, Tool, ToolMemory, baseline_of, finalize_brush, tool};
use layer_core::color::RgbSpace;
use layer_core::paper::{paper_asset_id, paper_id_from_asset};
use layer_core::recipe::{self, Converted, PictureUse, Recipe, built_in_picture, built_in_picture_name, differences, from_snapshot};
use layer_core::tip_masks::{tip_asset_id, tip_id_from_asset};
use layer_core::{AssetId, BrushSecondTip, BrushSnapshot, DefaultBrushPreset, SecondTipMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FROZEN: &str = include_str!("../../../assets/brushes/beta-built-ins.jsonl");

pub fn picture_name(asset: &AssetId) -> String {
    let own = || tip_id_from_asset(&asset.0).or_else(|| paper_id_from_asset(&asset.0));
    built_in_picture_name(&asset.0).or_else(own).unwrap_or(&asset.0).to_owned()
}

pub fn picture_asset(kind: PictureUse, name: &str) -> Option<AssetId> {
    let own = if kind == PictureUse::Tip { tip_asset_id(name) } else { paper_asset_id(name) };
    Some(AssetId::from(built_in_picture(name).unwrap_or(&own)))
}

pub fn recipe_tool(tool: Tool) -> recipe::Tool {
    match tool {
        Tool::Pen => recipe::Tool::Pen,
        Tool::Pencil => recipe::Tool::Pencil,
        Tool::Brush => recipe::Tool::Brush,
        Tool::Eraser => recipe::Tool::Eraser,
        Tool::Airbrush => recipe::Tool::Airbrush,
        Tool::Blend => recipe::Tool::Blend,
        Tool::Liquify => recipe::Tool::Liquify,
        Tool::Clone => recipe::Tool::Clone,
        Tool::Heal => recipe::Tool::Heal,
        Tool::SpotHeal => recipe::Tool::SpotHeal,
    }
}

#[derive(Serialize, Deserialize)]
struct Frozen {
    base: u32,
    stamp: bool,
    brush: BrushSnapshot,
}

fn frozen(base: DefaultBrushPreset, stamp: bool) -> Option<BrushSnapshot> {
    let start = format!("{{\"base\":{},\"stamp\":{stamp},", base as u32);
    let line = FROZEN.lines().find(|line| line.starts_with(&start))?;
    Some(serde_json::from_str::<Frozen>(line).expect("a frozen brush").brush)
}

#[derive(Clone, Debug)]
pub struct OldBrush {
    pub recipe: Recipe,
    pub left_out: Vec<String>,
    pub woken: BrushFields,
}

impl BrushFields {
    fn under(&self, changes: &Self) -> Self {
        let mut both = changes.clone();
        for (id, value) in &self.settings { both.settings.entry(id.clone()).or_insert(*value); }
        for (id, color) in &self.colors { both.colors.entry(id.clone()).or_insert(*color); }
        for (key, curve) in &self.curves { both.curves.entry(*key).or_insert_with(|| curve.clone()); }
        both
    }

    fn drop_idle<K: Ord + Clone, V>(&mut self, values: fn(&mut Self) -> &mut BTreeMap<K, V>, missing: &dyn Fn(&Self) -> Vec<String>) {
        for key in values(self).keys().cloned().collect::<Vec<_>>() {
            let before = missing(self).len();
            let Some(value) = values(self).remove(&key) else { continue };
            if missing(self).len() > before { values(self).insert(key, value); }
        }
    }
}

impl ToolMemory {
    pub fn old_brush(&self, id: u32, recipe_id: &str) -> Result<OldBrush, String> {
        let BrushValues { baseline: Some(own), overrides: unsaved, .. } = self.values(id) else { return Err("Unknown brush".into()) };
        let OwnBrush { name, options, .. } = &self.brushes[&id];
        let base = self.base(id)?;
        let (number, tool) = (base as u32, tool(base as u32));
        let swept = frozen(base, false).expect("a frozen brush");
        let mut brush = baseline_of(swept, frozen(base, true), [&own, &unsaved].map(|layer| (&layer.settings, layer.images(), layer.brush_type)));
        if let Some(target) = own.brush_type { brush = rebase_brush_onto(&brush, target, || frozen(target.template_preset(), false).expect("a frozen template")); }
        let mut brush = Self::apply_values(number, brush, &own.settings, &own.colors, own.images(), own.brush_type, options.as_ref(), RgbSpace::Srgb)?;
        finalize_brush(number, &mut brush, Some(&own.settings), None, own.brush_type.is_some(), Some(&own.curves), None, None);
        let at_work = |brush: &BrushSnapshot| {
            let mut settled = brush.clone();
            settle_for(number, &mut settled, StrokeUse { erases: tool == Tool::Eraser, coverage: false });
            settled.second_tip.filter(|second| second.mode != SecondTipMode::Off)
        };
        let changed_from = |brush: &BrushSnapshot, changes: &BrushFields, saved: Option<&BrushFields>| {
            Self::configured(number, brush.clone(), &changes.settings, saved.map(|own| &own.settings), &changes.colors, &changes.curves,
                saved.map(|own| &own.curves), changes.images(), changes.brush_type, None, RgbSpace::Srgb)
        };
        let mut changed = changed_from(&brush, &unsaved, Some(&own))?;
        changed.second_tip = at_work(&changed);
        let mut second_strength = None;
        brush.second_tip = match at_work(&brush) {
            Some(second) if second.strength > 0.0 => Some(second),
            saved => changed.second_tip.clone().filter(|later| saved.as_ref() != Some(later)).map(|later| {
                second_strength = Some(later.strength).filter(|strength| *strength > 0.0 && !unsaved.settings.contains_key("second_strength"));
                BrushSecondTip { strength: 0.0, ..saved.unwrap_or(later) }
            }),
        };
        let recipe_of = |brush: &BrushSnapshot| from_snapshot(brush, recipe_id, name, recipe_tool(tool), &picture_name);
        let Converted { recipe, mut left_out } = recipe_of(&brush);
        let compiled = recipe::compile(&recipe, &picture_asset).map_err(|mistakes| mistakes[0].to_string())?.brush;
        let wanted = recipe_of(&changed).recipe;
        let missing = |woken: &BrushFields| changed_from(&compiled, &woken.under(&unsaved), None).map_or_else(|why| vec![why], |now| {
            differences(&recipe_of(&BrushSnapshot { second_tip: changed.second_tip.clone(), ..now }).recipe, &wanted)
        });
        let mut woken = BrushFields::default();
        if !missing(&woken).is_empty() {
            let now = changed_from(&compiled, &unsaved, None)?;
            let asleep = every_id().filter(|id| !is_second_tip_setting(id)).filter_map(|id| Some((id, value(&changed, id).filter(|v| value(&now, id) != Some(*v))?)));
            woken.settings.extend(asleep.map(|(id, value)| (id.to_owned(), value)));
            (woken.colors, woken.curves) = (own.colors.clone(), own.curves.clone());
            woken.drop_idle(|woken| &mut woken.settings, &missing);
            woken.drop_idle(|woken| &mut woken.colors, &missing);
            woken.drop_idle(|woken| &mut woken.curves, &missing);
            left_out.extend(missing(&woken).into_iter().map(|what| format!("{what} in the unsaved changes")));
        }
        woken.settings.extend(second_strength.map(|strength| ("second_strength".to_owned(), strength)));
        Ok(OldBrush { recipe, left_out, woken })
    }
}

#[cfg(test)]
#[path = "brush_recipes_tests.rs"]
mod tests;
