use super::{Converted, Effect, Part, Recipe, Response, Rule, Tip, TipImage, TipOrder, from_snapshot};
use crate::{AssetId, BrushSnapshot};
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn updated(recipe: &Recipe, before: &BrushSnapshot, after: &BrushSnapshot, picture: &dyn Fn(&AssetId) -> String) -> Converted {
    let [old, new] = [before, after].map(|brush| from_snapshot(brush, &recipe.id, &recipe.name, recipe.tool, picture));
    let left_out = new.left_out.into_iter().filter(|what| !old.left_out.contains(what)).collect();
    let (old, new) = (old.recipe, new.recipe);
    let mut out = recipe.clone();
    if old.second_color != new.second_color { out.second_color = new.second_color; }
    put_part(&mut out.main, old.main, new.main, &after.tip_ids);
    match (&mut out.second, old.second, new.second) {
        (Some(out), Some(old), Some(new)) => {
            if old.combine != new.combine { out.combine = new.combine; }
            if old.strength != new.strength { out.strength = new.strength; }
            if old.size_ratio != new.size_ratio { out.size_ratio = new.size_ratio; }
            if old.size_offset_px != new.size_offset_px { out.size_offset_px = new.size_offset_px; }
            let second_ids = after.second_brush.as_ref().map_or(&[][..], |second| &second.brush.tip_ids);
            put_part(&mut out.part, old.part, new.part, second_ids);
        }
        (second, old, new) if old != new => {
            *second = new.map(|mut added| {
                if added.part.id == out.main.id {
                    added.part.id = if out.main.id == "second" { "main" } else { "second" }.into();
                }
                added
            });
        }
        _ => {}
    }
    Converted { recipe: out.canonical(), left_out }
}

fn put_part(out: &mut Part, old: Part, new: Part, after_tip_ids: &[Arc<str>]) {
    if old.engine == new.engine {
        put_changes(&mut out.settings, &old.settings, &new.settings);
        out.rules.retain(|rule| rule.starting_value().is_none() || old.settings.get(rule.target) == new.settings.get(rule.target)
            || new.rules.iter().any(|kept| same(kept, rule)));
        put_changes(&mut out.procreate, &old.procreate, &new.procreate);
        put_changes(&mut out.curves, &old.curves, &new.curves);
        if old.texture != new.texture { out.texture = new.texture; }
        put_rules(&mut out.rules, &old.rules, &new.rules);
        put_tip(&mut out.tip, old.tip, new.tip, after_tip_ids);
    } else {
        *out = Part { id: out.id.clone(), ..new };
    }
}

fn put_tip(out: &mut Tip, old: Tip, new: Tip, after_tip_ids: &[Arc<str>]) {
    if old.second_color != new.second_color { out.second_color = new.second_color; }
    if old.shape != new.shape { out.shape = new.shape; }
    if old.order != new.order { out.order = new.order; }
    if old.images != new.images {
        let mut kept: Vec<Option<TipImage>> = std::mem::take(&mut out.images).into_iter().map(Some).collect();
        let explicit_ids = after_tip_ids.len() == new.images.len();
        let carry = |mut existing: TipImage, added: &TipImage| {
            let same_picture = || old.images.iter().filter(|before| before.image == existing.image);
            let before = same_picture().find(|before| before.id == existing.id).or_else(|| same_picture().next()).and_then(|before| before.weight);
            if before.unwrap_or(1.0) != added.weight.unwrap_or(1.0) { existing.weight = added.weight; }
            existing.color = added.color;
            existing
        };
        let mut matched: Vec<Result<TipImage, TipImage>> = new.images.into_iter().map(Err).collect();
        for (i, slot) in matched.iter_mut().enumerate() {
            let Err(added) = slot else { continue };
            let target_id = if explicit_ids { after_tip_ids[i].as_ref() } else { added.id.as_str() };
            if target_id.is_empty() { continue; }
            if let Some(at) = kept.iter().position(|existing| {
                existing.as_ref().is_some_and(|existing| existing.id == target_id && existing.image == added.image)
            }) {
                *slot = Ok(carry(kept[at].take().unwrap(), added));
            }
        }
        for (i, slot) in matched.iter_mut().enumerate() {
            let Err(added) = slot else { continue };
            if explicit_ids && after_tip_ids[i].is_empty() { continue; }
            if let Some(at) = kept.iter().position(|existing| {
                existing.as_ref().is_some_and(|existing| existing.image == added.image)
            }) {
                *slot = Ok(carry(kept[at].take().unwrap(), added));
            }
        }
        let mut used: Vec<String> = matched.iter().filter_map(|item| item.as_ref().ok().map(|image| image.id.clone())).collect();
        out.images = matched.into_iter().map(|item| match item {
            Ok(image) => image,
            Err(mut added) => {
                let id = std::iter::once(added.id.clone())
                    .chain((1..).map(|n| format!("tip-{n}")))
                    .find(|id| !used.contains(id))
                    .unwrap_or_default();
                used.push(id.clone());
                added.id = id;
                added
            }
        }).collect();
    }
    if out.images.len() < 2 { out.order = None; }
    if out.order != Some(TipOrder::Random) {
        for image in &mut out.images { image.weight = None; }
    }
}

pub fn differences(a: &Recipe, b: &Recipe) -> Vec<String> {
    let mut diffs = part_differences(&a.main, &b.main);
    if a.second_color != b.second_color { diffs.push("second color".into()); }
    match (&a.second, &b.second) {
        (Some(x), Some(y)) => {
            if x.combine != y.combine { diffs.push("second join".into()); }
            if x.strength != y.strength { diffs.push("second strength".into()); }
            if x.size_ratio != y.size_ratio { diffs.push("second size ratio".into()); }
            if x.size_offset_px != y.size_offset_px { diffs.push("second size offset".into()); }
            diffs.extend(part_differences(&x.part, &y.part).into_iter().map(|what| format!("second {what}")));
        }
        (None, None) => {}
        _ => diffs.push("second brush".into()),
    }
    diffs
}

fn part_differences(x: &Part, y: &Part) -> Vec<String> {
    let settings = changes(&x.settings, &y.settings).chain(changes(&x.procreate, &y.procreate)).chain(changes(&x.curves, &y.curves));
    let mut rules: Vec<_> = y.rules.iter().collect();
    let gone = x.rules.iter().filter(|rule| rules.iter().position(|other| same(rule, other)).map(|at| rules.remove(at)).is_none()).collect::<Vec<_>>();
    let rules = gone.into_iter().chain(rules).map(|rule| format!("{} by {}", rule.target, rule.by().map_or("always", |input| input.id())));
    let rest = [(x.tip != y.tip, "tip"), (x.texture != y.texture, "texture")];
    settings.map(str::to_owned).chain(rules).chain(rest.into_iter().filter(|(differs, _)| *differs).map(|(_, what)| what.to_owned())).collect()
}

fn same(a: &Rule, b: &Rule) -> bool {
    let effect = if a.steady().is_some() && a.steady() == b.steady() { &b.effect } else { &a.effect };
    Rule { id: b.id.clone(), effect: effect.clone(), ..a.clone() } == *b
}

fn changes<'a, K: Copy + Ord, V: PartialEq>(old: &'a BTreeMap<K, V>, new: &'a BTreeMap<K, V>) -> impl Iterator<Item = K> + 'a {
    old.keys().chain(new.keys().filter(|id| !old.contains_key(*id))).filter(|id| old.get(*id) != new.get(*id)).copied()
}

fn put_changes<K: Copy + Ord, V: Clone + PartialEq>(out: &mut BTreeMap<K, V>, old: &BTreeMap<K, V>, new: &BTreeMap<K, V>) {
    for id in changes(old, new) {
        match new.get(&id) { Some(value) => { out.insert(id, value.clone()); } None => { out.remove(&id); } }
    }
}

fn rule_similarity(a: &Rule, b: &Rule) -> u8 {
    u8::from(a.how == b.how) * 2
        + u8::from(a.effect == b.effect) * 8
        + u8::from(a.when == b.when) * 4
        + u8::from(a.scale == b.scale) * 4
        + u8::from(a.when.keys().eq(b.when.keys())) * 2
        + u8::from(a.scale.as_ref().map(|s| s.by) == b.scale.as_ref().map(|s| s.by)) * 2
        + u8::from(a.scale.as_ref().map(|s| &s.curve) == b.scale.as_ref().map(|s| &s.curve))
}

fn put_rules(out: &mut Vec<Rule>, old: &[Rule], new: &[Rule]) {
    let place = |rule: &Rule| (rule.target, rule.by());
    let mut added: Vec<&Rule> = new.iter().collect();
    let mut claimed = vec![false; out.len()];
    let mut gone = Vec::new();
    for rule in old {
        if let Some(at) = added.iter().position(|candidate| same(rule, candidate)) {
            added.remove(at);
            if let Some(pos) = out.iter().enumerate().position(|(i, existing)| !claimed[i] && same(existing, rule)) {
                claimed[pos] = true;
            }
        } else {
            gone.push(rule);
        }
    }
    let mut paired: Vec<Option<usize>> = vec![None; gone.len()];
    let mut used_added = vec![false; added.len()];
    let mut candidates: Vec<(u8, usize, usize)> = Vec::new();
    for (gi, old_rule) in gone.iter().enumerate() {
        for (ai, new_rule) in added.iter().enumerate() {
            if place(old_rule) == place(new_rule) {
                candidates.push((rule_similarity(old_rule, new_rule), gi, ai));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (_, gi, ai) in candidates {
        if paired[gi].is_none() && !used_added[ai] {
            paired[gi] = Some(ai);
            used_added[ai] = true;
        }
    }
    let mut out_for: Vec<Option<usize>> = vec![None; gone.len()];
    for (gi, old_rule) in gone.iter().enumerate() {
        if let Some(pos) = out.iter().enumerate().position(|(i, existing)| !claimed[i] && same(existing, old_rule)) {
            claimed[pos] = true;
            out_for[gi] = Some(pos);
        }
    }
    let mut fallback: Vec<(u8, usize, usize)> = Vec::new();
    for (gi, old_rule) in gone.iter().enumerate() {
        if out_for[gi].is_some() { continue; }
        for (oi, existing) in out.iter().enumerate() {
            if !claimed[oi] && place(existing) == place(old_rule) {
                fallback.push((rule_similarity(existing, old_rule), gi, oi));
            }
        }
    }
    fallback.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (_, gi, oi) in fallback {
        if out_for[gi].is_none() && !claimed[oi] {
            claimed[oi] = true;
            out_for[gi] = Some(oi);
        }
    }
    let mut drop_out = vec![false; out.len()];
    for (gi, old_rule) in gone.iter().enumerate() {
        let Some(oi) = out_for[gi] else {
            if let Some(ai) = paired[gi] {
                used_added[ai] = false;
            }
            continue;
        };
        match paired[gi] {
            Some(ai) => put_rule(&mut out[oi], old_rule, added[ai]),
            None => drop_out[oi] = true,
        }
    }
    let mut idx = 0;
    out.retain(|_| {
        let keep = !drop_out[idx];
        idx += 1;
        keep
    });
    for (ai, rule) in added.into_iter().enumerate() {
        if used_added[ai] { continue; }
        let id = format!("{}-{}", rule.by().map_or("always", |input| input.id()), rule.target);
        let id = std::iter::once(id.clone()).chain((2..).map(|n| format!("{id}-{n}"))).find(|id| out.iter().all(|rule| rule.id != *id));
        out.push(Rule { id: id.unwrap_or_default(), ..rule.clone() });
    }
}

fn put_response(out: &mut Response, old: &Response, new: &Response) {
    if old.by != new.by {
        *out = new.clone();
        return;
    }
    if old.range != new.range { out.range = new.range; }
    if old.curve != new.curve { out.curve = new.curve.clone(); }
}

fn put_rule(rule: &mut Rule, old: &Rule, new: &Rule) {
    if old.how != new.how { rule.how = new.how; }
    match (&mut rule.effect, &old.effect, &new.effect) {
        (Effect::Driven(response, out), Effect::Driven(old, old_out), Effect::Driven(new, new_out)) => {
            put_response(response, old, new);
            if old_out != new_out { *out = *new_out; }
        }
        (effect, old, new) if old != new => *effect = new.clone(),
        _ => {}
    }
    put_changes(&mut rule.when, &old.when, &new.when);
    if old.scale != new.scale {
        match (&mut rule.scale, &old.scale, &new.scale) {
            (Some(out), Some(old), Some(new)) => put_response(out, old, new),
            (scale, _, new) => *scale = new.clone(),
        }
    }
}
