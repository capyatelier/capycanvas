use crate::brush_pack::{BrushImportRefusal, base_of, set_or_remove};
use crate::brush_settings::{BrushFields, rebase_brush_onto, valid_curve_choice};
use crate::profile_library::profile_identity;
use crate::tool_settings::{LONGEST_FADE, StrokeUse, borrow_second_tip_image, dynamic_for, every_id, fade_steps, is_second_tip_setting, paints_color_for, settle_for, value, words};
use crate::tools::{OwnBrush, Tool, ToolMemory, baseline_of, defaults, finalize_brush, preset, tool};
use crate::{BrushCurveKey, BrushType, CurveChoice, CurveOverrides, Localizer, PenInput, TipTarget};
use layer_core::authored::PortableId;
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::paper::{paper_asset_id, paper_id_from_asset};
use layer_core::recipe::{
    self, Compiled, Converted, Engine, PictureUse, Recipe, RuleShape, SavedRecipe, built_in_picture, built_in_picture_name, compile, differences, draw_curves,
    from_snapshot, pressure_curves, rule_shapes, smooth_curves, updated,
};
use layer_core::tip_masks::{tip_asset_id, tip_id_from_asset};
use layer_core::{AmplitudeLaw, AssetId, BrushCombine, BrushSecond, BrushSensor, BrushSnapshot, BrushTarget, BrushTip, DefaultBrushPreset, ResponseChannel, SecondBrushJoin, TipSecondColor};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::f32::consts::FRAC_PI_2;
use std::sync::{Arc, LazyLock, OnceLock};

pub(crate) const NEEDS_NEWER: &str = "This brush requires a newer version of Capy Canvas";
const FROZEN: &str = include_str!("../../../assets/brushes/beta-built-ins.jsonl");

pub fn picture_name(asset: &AssetId) -> String {
    let own = || tip_id_from_asset(&asset.0).or_else(|| paper_id_from_asset(&asset.0));
    built_in_picture_name(&asset.0).or_else(own).unwrap_or(&asset.0).to_owned()
}

pub fn picture_asset(kind: PictureUse, name: &str) -> Option<AssetId> {
    let own = if kind.is_tip() { tip_asset_id(name) } else { paper_asset_id(name) };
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

#[derive(Deserialize)]
#[serde(default)]
struct BetaSecondTip {
    tip: BrushTip,
    mode: String,
    strength: f32,
    size: f32,
    spacing: f32,
    roundness: f32,
    angle: f32,
    follow: f32,
    rotation_jitter: f32,
    scatter_along: f32,
    scatter_across: f32,
    count: u8,
}

impl Default for BetaSecondTip {
    fn default() -> Self {
        Self {
            tip: BrushTip::AnalyticEllipse,
            mode: "Off".into(),
            strength: 1.0,
            size: 1.0,
            spacing: 0.25,
            roundness: 1.0,
            angle: 0.0,
            follow: 0.0,
            rotation_jitter: 0.0,
            scatter_along: 0.0,
            scatter_across: 0.0,
            count: 1,
        }
    }
}

impl BetaSecondTip {
    fn apply(self, brush: &mut BrushSnapshot) {
        match self.mode.as_str() {
            "Color" => {
                brush.second_color = Some(TipSecondColor { tip: self.tip, strength: self.strength });
            }
            "Multiply" | "LinearHeight" => {
                let join = if self.mode == "LinearHeight" { SecondBrushJoin::Wash } else { SecondBrushJoin::Multiply };
                let mut second = BrushSecond {
                    join,
                    strength: self.strength,
                    size_ratio: f64::from(self.size),
                    ..BrushSecond::default()
                };
                second.brush.tip = self.tip;
                second.brush.diameter = BrushSecond::diameter_for(f64::from(brush.diameter), f64::from(self.size), 0.0);
                second.brush.spacing = self.spacing;
                second.brush.aspect = (1.0 / self.roundness).clamp(0.02, 50.0);
                second.brush.angle_radians = self.angle;
                second.brush.shape.follow_direction = self.follow;
                second.brush.shape.rotation_jitter = self.rotation_jitter * 0.5;
                second.brush.path.jitter_along = self.scatter_along;
                second.brush.path.jitter_across = self.scatter_across;
                second.brush.shape.count = self.count;
                second.brush.rendering.anti_aliasing = brush.rendering.anti_aliasing;
                brush.second_brush = Some(second);
            }
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct BetaBrush {
    #[serde(flatten)]
    brush: BrushSnapshot,
    #[serde(default)]
    second_tip: Option<BetaSecondTip>,
}

impl BetaBrush {
    fn into_snapshot(mut self) -> BrushSnapshot {
        if let Some(second) = self.second_tip { second.apply(&mut self.brush); }
        self.brush
    }
}

#[derive(Deserialize)]
struct Frozen {
    brush: BetaBrush,
}

fn frozen_line(base: DefaultBrushPreset, stamp: bool) -> Option<&'static (&'static str, OnceLock<BrushSnapshot>)> {
    type Line = (&'static str, OnceLock<BrushSnapshot>);
    static LINES: LazyLock<HashMap<&str, Line>> = LazyLock::new(|| {
        FROZEN.lines().filter_map(|line| Some((line.split_once(",\"brush\"")?.0, (line, OnceLock::new())))).collect()
    });
    LINES.get(&*format!("{{\"base\":{},\"stamp\":{stamp}", base as u32))
}

fn frozen(base: DefaultBrushPreset, stamp: bool) -> Option<BrushSnapshot> {
    let (line, brush) = frozen_line(base, stamp)?;
    Some(brush.get_or_init(|| serde_json::from_str::<Frozen>(line).expect("a frozen brush").brush.into_snapshot()).clone())
}

#[derive(Clone, Debug)]
pub struct OldBrush {
    pub recipe: Recipe,
    pub left_out: Vec<String>,
    pub woken: BrushFields,
}

impl BrushFields {
    pub(crate) fn added_to(&self, changes: &Self) -> Self {
        let mut both = changes.clone();
        both.settings.extend(self.settings.clone());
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

fn beta_second_at_work(base: u32, brush: &BrushSnapshot) -> (Option<BrushSecond>, Option<TipSecondColor>) {
    let mut settled = brush.clone();
    let erases = tool(base) == Tool::Eraser;
    borrow_second_tip_image(&mut settled);
    let (stamp, wet, paints, aa) = (settled.is_stamp(), settled.wet_mix.is_active(), paints_color_for(base, &settled), settled.rendering.anti_aliasing);
    let second_color = settled.second_color.filter(|_| stamp && wet && !erases && paints);
    let second_brush = settled.second_brush
        .filter(|second| second.join.is_active() && stamp && !wet)
        .map(|mut second| {
            second.brush.rendering.anti_aliasing = aa;
            second
        });
    (second_brush, second_color)
}

pub(crate) fn brush_type(engine: Engine) -> Option<BrushType> {
    Some(match engine {
        Engine::Stamp | Engine::Procreate => BrushType::Stamp,
        Engine::DryMedia => BrushType::DryMedia,
        Engine::Ink => BrushType::Ink,
        Engine::Watercolor => BrushType::Watercolor,
        Engine::Blend | Engine::Filter => BrushType::Blender,
        Engine::Liquify => BrushType::Liquify,
        Engine::Retouch => return None,
    })
}

fn at_full_pressure(part: &BrushSnapshot, size: f32) -> [f32; 3] {
    let full = |target, channel| {
        let lane = part.natural_curve_sample(channel, part.natural_curve_sample(ResponseChannel::PressureOverall, 1.0));
        let rules = part.mappings.iter().filter(|rule| (rule.target, rule.sensor, rule.combine) == (target, BrushSensor::Pressure, BrushCombine::Multiply) && rule.when().is_empty());
        rules.map(|rule| rule.curve.sample(lane) * rule.output_scale + rule.output_bias).product::<f32>()
    };
    [
        size / if part.shape.amplitude_law == AmplitudeLaw::Symmetric { part.aspect.min(1.0) } else { 1.0 } * full(BrushTarget::Diameter, ResponseChannel::PressureSize),
        part.flow * full(BrushTarget::Flow, ResponseChannel::TransferModulation).min(1.0),
        part.opacity * part.stamp_opacity * full(BrushTarget::Opacity, ResponseChannel::PressureOpacity).min(1.0),
    ]
}

fn keep_part(old: &BrushSnapshot, new: &mut BrushSnapshot, sizes: [f32; 2]) -> f32 {
    let (was, is) = (at_full_pressure(old, sizes[0]), at_full_pressure(new, sizes[1]));
    let [size, flow, opacity] = std::array::from_fn(|at| if was[at] > 0.0 && is[at] > 0.0 { was[at] / is[at] } else { 1.0 });
    let turns = !new.tip.is_mask() && new.aspect != 1.0 && (new.aspect < 1.0) != (new.shape.follow_tilt > 0.5);
    let quarters = |part: &BrushSnapshot| if turns && part.shape.amplitude_law == AmplitudeLaw::Symmetric { FRAC_PI_2 } else { 0.0 };
    (new.flow, new.opacity, new.angle_radians) = ((new.flow * flow).min(1.0), (new.opacity * opacity).min(1.0), old.angle_radians - quarters(old) + quarters(new));
    size
}

pub(crate) fn keep_full_pressure(old: &BrushSnapshot, new: &mut BrushSnapshot) {
    let was = new.diameter;
    new.diameter *= keep_part(old, new, [old.diameter, was]);
    if let Some((from, second)) = old.second_brush.as_ref().zip(new.second_brush.as_mut()) {
        let sizes = [from.resolved_diameter(old.diameter), second.resolved_diameter(new.diameter)];
        let size = f64::from(keep_part(&from.brush, &mut second.brush, sizes));
        (second.size_ratio, second.size_offset, second.main_size) = (second.size_ratio * size, second.size_offset * size, None);
        second.main_flow = second.main_flow.map(|_| new.flow);
    }
}

type Styled = ((u32, bool, BrushSnapshot), BrushSnapshot);
thread_local! { static LAST_STYLED: RefCell<Option<Styled>> = const { RefCell::new(None) }; }

pub(crate) fn in_style(base: u32, brush: BrushSnapshot, procreate: bool) -> BrushSnapshot {
    let asked = (base, procreate, brush);
    let known = LAST_STYLED.with_borrow(|last| last.as_ref().filter(|(of, _)| *of == asked).map(|(_, styled)| styled.clone()));
    known.unwrap_or_else(|| {
        let mut brush = asked.2.clone();
        let restyle = |part: &mut BrushSnapshot| {
            part.mappings = part.mappings.iter().filter_map(words::rule_in_both).collect();
            part.natural_curves = None;
            words::set_style(part, procreate);
        };
        restyle(&mut brush);
        if let Some(second) = &mut brush.second_brush { restyle(&mut second.brush); }
        let recipe = from_snapshot(&brush, "", "", recipe_tool(tool(base)), &picture_name).recipe;
        let mut styled = compile(&recipe, &picture_asset).map_or(brush, |compiled| compiled.brush);
        keep_full_pressure(&asked.2, &mut styled);
        LAST_STYLED.set(Some((asked, styled.clone())));
        styled
    })
}

pub(crate) fn saved_curves(recipe: &Recipe) -> CurveOverrides {
    let parts = [(TipTarget::Primary, Some(&recipe.main)), (TipTarget::Second, recipe.second.as_ref().map(|second| &second.part))];
    let mut curves: CurveOverrides = parts.into_iter().filter_map(|(tip, part)| Some((tip, part?)))
        .flat_map(|(tip, part)| pressure_curves(part).filter_map(move |(channel, points)| Some((BrushCurveKey::of_channel(tip, channel)?, CurveChoice::Points(points))))).collect();
    let (rules, second): (Vec<_>, Vec<_>) = rule_shapes(recipe).into_iter().partition(|rule| rule.on_main);
    curves.extend(second.into_iter().filter(|rule| rule.drawn).filter_map(|rule| {
        let key = dynamic_for(TipTarget::Second, rule.target, rule.sensor, rule.place)?;
        Some((BrushCurveKey::Setting(key), CurveChoice::Points(rule.points)))
    }));
    for input in PenInput::ALL {
        let rules = || rules.iter().filter(|rule| PenInput::of(rule.sensor) == input);
        let as_many = |rule: &&RuleShape| (rules().filter(|other| (&other.points, other.drawn) == (&rule.points, rule.drawn)).count(), !rule.drawn);
        let Some(shared) = rules().rev().max_by_key(as_many) else { continue };
        let own = |rule: &RuleShape| (&rule.points, rule.drawn) != (&shared.points, shared.drawn);
        for rule in rules() {
            let beside_own = rules().any(|first| (first.target, first.sensor, first.place) == (rule.target, rule.sensor, 0) && own(first));
            if !(rule.drawn || shared.drawn || beside_own) { continue; }
            let key = if own(rule) || beside_own { dynamic_for(TipTarget::Primary, rule.target, rule.sensor, rule.place).map(BrushCurveKey::Setting) } else { Some(BrushCurveKey::Input(input)) };
            curves.extend(key.map(|key| (key, CurveChoice::Points(rule.points.clone()))));
        }
    }
    curves
}

#[derive(Clone, Debug)]
pub struct Look {
    pub saved: SavedRecipe,
    pub brush: BrushSnapshot,
    pub curves: CurveOverrides,
}

impl Look {
    pub fn read(saved: &SavedRecipe, name: &str) -> Result<Self, String> {
        saved.read(name).and_then(|recipe| Self::of(saved.clone(), &recipe)).ok_or_else(|| NEEDS_NEWER.into())
    }

    fn of(saved: SavedRecipe, recipe: &Recipe) -> Option<Self> {
        let Compiled { brush } = compile(recipe, &picture_asset).ok()?;
        Some(Self { saved, brush, curves: saved_curves(recipe) })
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Kept(Arc<Known>);

#[derive(Debug, Default)]
struct Known {
    other_type: OnceLock<Option<BrushType>>,
    look: OnceLock<Look>,
    base: OnceLock<u32>,
}

impl PartialEq for Kept {
    fn eq(&self, _: &Self) -> bool { true }
}

impl OwnBrush {
    pub(crate) fn from_recipe(base: u32, name: String, recipe: SavedRecipe) -> Self {
        Self { base, name, recipe: Some(recipe), ..Self::default() }
    }

    pub(crate) fn images(&self) -> crate::SavedBrushImages<'_> {
        crate::SavedBrushImages { tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(), texture: self.texture.as_ref(), second_texture: None }
    }

    pub(crate) fn put(&mut self, recipe: SavedRecipe) { (self.recipe, self.kept) = (Some(recipe), Kept::default()); }

    pub(crate) fn known_base(&self) -> u32 {
        let Some(recipe) = self.recipe.as_ref().filter(|_| preset(self.base).is_err()) else { return self.base };
        *self.kept.0.base.get_or_init(|| base_of(recipe))
    }

    pub(crate) fn portable_id(&self, number: u32) -> PortableId {
        self.recipe.as_ref().and_then(SavedRecipe::id).or(self.uid).unwrap_or_else(|| {
            let look = Self { name: String::new(), original: None, meta: None, generation: 0, ..self.clone() };
            let digest = profile_identity(&serde_json::to_vec(&(number, look)).expect("a saved brush is JSON"));
            digest[..32].parse().expect("half a checksum")
        })
    }

    pub(crate) fn other_type(&self) -> Option<BrushType> {
        let Some(saved) = &self.recipe else { return self.brush_type };
        *self.kept.0.other_type.get_or_init(|| {
            brush_type(saved.engine()?).filter(|kind| preset(self.known_base()).is_ok_and(|base| BrushType::of(&defaults(base)) != Some(*kind)))
        })
    }

    pub(crate) fn look(&self, number: u32) -> &Look {
        self.kept.0.look.get_or_init(|| {
            let recipe = match &self.recipe {
                Some(saved) => saved.read(&self.name),
                None => self.converted(number, &BrushFields::default()).ok().map(|old| old.recipe),
            };
            let kept = self.recipe.clone().filter(|saved| saved.id().is_some() && (recipe.is_some() || saved.is_readable()));
            let saved = |recipe: &Recipe| kept.clone().or_else(|| recipe.try_into().ok());
            recipe.and_then(|recipe| Look::of(saved(&recipe)?, &recipe)).unwrap_or_else(|| {
                let base = self.known_base();
                let brush = defaults(preset(base).unwrap_or(DefaultBrushPreset::Paintbrush));
                let plain = from_snapshot(&brush, &self.portable_id(number).to_string(), &self.name, recipe_tool(tool(base)), &picture_name).recipe;
                Look { saved: saved(&plain).expect("a built-in brush can be saved"), brush, curves: CurveOverrides::new() }
            })
        })
    }

    pub(crate) fn recipe_named(&self, number: u32, name: &str, l: &Localizer) -> Result<SavedRecipe, String> {
        let kept = &self.look(number).saved;
        kept.read(name).map_or_else(|| Ok(kept.clone()), |recipe| saved(&Recipe { name: name.into(), ..recipe }, l))
    }

    fn as_the_beta_painted(&self, unsaved: &BrushFields) -> Result<(BrushFields, [BrushSnapshot; 2]), String> {
        let base = preset(self.base)?;
        let (swept, stamp) = (frozen(base, false).ok_or("This brush has no recipe")?, frozen(base, true));
        let typed = |brush: BrushSnapshot, target: Option<BrushType>| match target {
            Some(target) => rebase_brush_onto(&brush, target, || frozen(target.template_preset(), false).expect("a frozen template")),
            None => brush,
        };
        let mut own = BrushFields {
            settings: self.settings.clone(), colors: self.colors.clone(), curves: self.curves.clone(), tip: self.tip.clone().filter(|tip| tip.is_valid()),
            second_tip: self.second_tip.clone().filter(|tip| tip.is_valid()), texture: self.texture.clone().filter(|texture| texture.is_valid()), brush_type: self.brush_type,
            ..BrushFields::default()
        };
        own.colors.retain(|key, color| key == "secondary_color" && color.validate_working_spaces().is_ok());
        let start = |layers: &[&BrushFields]| baseline_of(swept.clone(), stamp.clone(), layers.iter().map(|layer| (&layer.settings, layer.images(), layer.brush_type)));
        let first = start(&[&own]);
        own.brush_type = own.brush_type.filter(|_| BrushType::of(&first).is_some());
        ToolMemory::retain_settings(base, typed(first, own.brush_type), own.brush_type.is_some(), own.texture.as_ref(), None, &mut own.settings);
        let natural = words::natural_in(&own.settings, [false; 2]);
        own.curves.retain(|key, choice| valid_curve_choice(*key, choice, false, natural));
        let options = self.options.as_ref().filter(|options| options.validate().is_ok());

        let brush = typed(start(&[&own, unsaved]), own.brush_type);
        let mut brush = ToolMemory::apply_values(self.base, brush, &own.settings, &own.colors, own.images(), own.brush_type, options, RgbSpace::Srgb)?;
        finalize_brush(self.base, &mut brush, Some(&own.settings), None, own.brush_type.is_some(), Some(&own.curves), None, None);
        let changed = self.changed(&brush, unsaved, Some(&own.settings), &own.curves)?;
        Ok((own, [brush, changed]))
    }

    fn changed(&self, brush: &BrushSnapshot, changes: &BrushFields, settings: Option<&BTreeMap<String, f32>>, curves: &CurveOverrides) -> Result<BrushSnapshot, String> {
        ToolMemory::configured(self.base, brush.clone(), &changes.settings, settings, &changes.colors, &changes.curves, Some(curves), changes.images(), changes.brush_type, None, RgbSpace::Srgb)
    }

    pub fn converted(&self, number: u32, unsaved: &BrushFields) -> Result<OldBrush, String> {
        let (own, [mut brush, mut changed]) = self.as_the_beta_painted(unsaved)?;
        (changed.second_brush, changed.second_color) = beta_second_at_work(self.base, &changed);
        let mut second_strength = None;
        let (saved_brush, saved_color) = beta_second_at_work(self.base, &brush);
        brush.second_brush = match saved_brush {
            Some(second) if second.strength > 0.0 => Some(second),
            saved => changed.second_brush.clone().filter(|later| saved.as_ref() != Some(later)).map(|later| {
                second_strength = Some(later.strength).filter(|strength| *strength > 0.0 && !unsaved.settings.contains_key("second_strength"));
                BrushSecond { strength: 0.0, ..saved.unwrap_or(later) }
            }),
        };
        brush.second_color = match saved_color {
            Some(color) if color.strength > 0.0 => Some(color),
            saved => changed.second_color.clone().filter(|later| saved.as_ref() != Some(later)).map(|later| {
                second_strength = Some(later.strength).filter(|strength| *strength > 0.0 && !unsaved.settings.contains_key("second_strength"));
                TipSecondColor { strength: 0.0, ..saved.unwrap_or(later) }
            }),
        };
        let id = self.portable_id(number).to_string();
        let recipe_of = |brush: &BrushSnapshot| from_snapshot(brush, &id, &self.name, recipe_tool(tool(self.base)), &picture_name);
        let wanted = recipe_of(&changed).recipe;
        let convert = |brush: &BrushSnapshot| -> Result<(OldBrush, Vec<String>), String> {
            let Converted { mut recipe, mut left_out } = recipe_of(brush);
            draw_curves(&mut recipe, own.curves.values().filter_map(CurveChoice::points));
            let saved = SavedRecipe::try_from(&recipe)?;
            let kept = saved.read(&self.name).ok_or("This brush has no recipe")?;
            left_out.extend(differences(&recipe, &kept));
            let look = Look::of(saved, &kept).ok_or("This brush has no recipe")?;
            let missing = |woken: &BrushFields| self.changed(&look.brush, &woken.added_to(unsaved), None, &look.curves).map_or_else(|why| vec![why], |now| {
                differences(&recipe_of(&BrushSnapshot { second_brush: changed.second_brush.clone(), second_color: changed.second_color.clone(), ..now }).recipe, &wanted)
            });
            let mut woken = BrushFields::default();
            if !missing(&woken).is_empty() {
                let now = self.changed(&look.brush, unsaved, None, &look.curves)?;
                let asleep = every_id().filter(|id| !is_second_tip_setting(id)).filter_map(|id| Some((id, value(&changed, id).filter(|v| value(&now, id) != Some(*v))?)));
                woken.settings.extend(asleep.map(|(id, value)| (id.to_owned(), value)));
                (woken.colors, woken.curves) = (own.colors.clone(), own.curves.clone());
                let second_color = RgbColor::from_linear(RgbSpace::Srgb, changed.color_dynamics.secondary_color_rgba_linear)?;
                woken.colors.entry("secondary_color".into()).or_insert(second_color);
                woken.drop_idle(|woken| &mut woken.settings, &missing);
                woken.drop_idle(|woken| &mut woken.colors, &missing);
                woken.drop_idle(|woken| &mut woken.curves, &missing);
            }
            let lost = missing(&woken).into_iter().map(|what| format!("{what} in the unsaved changes")).collect();
            Ok((OldBrush { recipe: kept, left_out, woken }, lost))
        };
        let (mut old, mut lost) = convert(&brush)?;
        if !lost.is_empty() && brush.senses(BrushSensor::FadeSteps) {
            let steps = (fade_steps(&changed) as u32).max(1);
            let longest = (LONGEST_FADE / steps).max(1) * steps;
            brush.path.fade_steps = if brush.path.fade_steps == 0 { longest } else { steps };
            let again = convert(&brush)?;
            if again.1.len() < lost.len() { (old, lost) = again; }
        }
        old.left_out.extend(lost);
        old.woken.settings.extend(second_strength.map(|strength| ("second_strength".to_owned(), strength)));
        Ok(old)
    }
}

pub(crate) fn saved(recipe: &Recipe, l: &Localizer) -> Result<SavedRecipe, String> {
    recipe.try_into().map_err(|_| BrushImportRefusal::MemoryBudget.message(l))
}

pub fn adopt_recipes(tools: &mut Json, touched: impl IntoIterator<Item = u32>) {
    let old = |id: &u32| tools["brushes"].get(id.to_string()).is_some_and(|own| own.get("recipe").is_none());
    let old: BTreeSet<_> = touched.into_iter().filter(old).collect();
    let Some(mut memory) = (!old.is_empty()).then(|| ToolMemory::deserialize(&*tools).ok()).flatten() else { return };
    memory.brushes.retain(|id, _| old.contains(id));
    memory.drop_unreadable();
    for (id, own) in memory.brushes.iter().filter(|(_, own)| own.recipe.is_some()) {
        let (own_key, unsaved) = (id.to_string(), memory.values(*id).overrides);
        tools["brushes"][&own_key]["recipe"] = json!(own.recipe);
        for (section, values) in [("overrides", json!(unsaved.settings)), ("colors", json!(unsaved.colors)), ("curves", json!(unsaved.curves))] {
            let Json::Object(values) = values else { continue };
            let number = |value: &Json| value.as_f64().map(|value| value as f32);
            let new = |(key, value): &(String, Json)| tools[section][&own_key].get(key).is_none_or(|stored| number(stored) != number(value));
            for (key, value) in values.into_iter().filter(new).collect::<Vec<_>>() { tools[section][&own_key][key] = value; }
        }
    }
}

impl ToolMemory {
    pub(crate) fn look(&self, id: u32) -> Option<&Look> { self.brushes.get(&id).map(|own| own.look(id)) }

    pub(crate) fn saved_curves(&self, id: u32) -> Option<&CurveOverrides> {
        self.look(id).filter(|_| !self.restyles(id)).map(|look| &look.curves)
    }

    pub(crate) fn recipe_with(&self, id: u32, keeps: impl Fn(&str) -> bool) -> Result<Recipe, String> {
        let base = self.base(id)? as u32;
        let mut values = self.overrides.get(&id).cloned().unwrap_or_default();
        values.retain(|key, _| keeps(key));
        let settled = |mut brush: BrushSnapshot| {
            settle_for(base, &mut brush, StrokeUse { erases: tool(base) == Tool::Eraser, coverage: false });
            brush
        };
        let after = settled(self.changed(id, &values, self.images(id))?);
        let mut recipe = match self.brushes.get(&id) {
            Some(own) => {
                let recipe = own.look(id).saved.read(&own.name).ok_or(NEEDS_NEWER)?;
                updated(&recipe, &settled(self.defaults(id)?), &after, &picture_name).recipe
            }
            None => from_snapshot(&after, &PortableId::random().to_string(), "", recipe_tool(tool(base)), &picture_name).recipe,
        };
        let own = smooth_curves(&after);
        draw_curves(&mut recipe, self.curves.get(&id).into_iter().flat_map(BTreeMap::values).filter_map(CurveChoice::points).chain(own.iter().map(Vec::as_slice)));
        Ok(recipe)
    }

    pub(crate) fn wake(&mut self, id: u32) {
        let unsaved = self.values(id).overrides;
        let Some(own) = self.brushes.get_mut(&id).filter(|own| own.recipe.is_none() && unsaved != BrushFields::default()) else { return };
        let Ok(OldBrush { recipe, woken, .. }) = own.converted(id, &unsaved) else { return };
        let Ok(recipe) = SavedRecipe::try_from(&recipe) else { return };
        if woken == BrushFields::default() && recipe == own.look(id).saved { return; }
        own.put(recipe);
        self.set_changes(id, woken.added_to(&unsaved));
    }

    pub(crate) fn set_changes(&mut self, id: u32, changes: BrushFields) {
        let BrushFields { settings, colors, curves, tip, second_tip, texture, second_texture, brush_type } = changes;
        set_or_remove(&mut self.overrides, id, Some(settings).filter(|settings| !settings.is_empty()));
        set_or_remove(&mut self.colors, id, Some(colors).filter(|colors| !colors.is_empty()));
        set_or_remove(&mut self.curves, id, Some(curves).filter(|curves| !curves.is_empty()));
        set_or_remove(&mut self.tips, id, tip);
        set_or_remove(&mut self.second_tips, id, second_tip);
        set_or_remove(&mut self.textures, id, texture);
        set_or_remove(&mut self.second_textures, id, second_texture);
        set_or_remove(&mut self.brush_types, id, brush_type);
    }
}

#[cfg(test)]
#[path = "brush_recipes_tests.rs"]
mod tests;
