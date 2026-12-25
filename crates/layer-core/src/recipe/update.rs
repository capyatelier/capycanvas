use super::{Converted, Effect, Part, Recipe, Rule, from_snapshot};
use crate::{AssetId, BrushSnapshot};
use std::collections::BTreeMap;

pub fn updated(recipe: &Recipe, before: &BrushSnapshot, after: &BrushSnapshot, picture: &dyn Fn(&AssetId) -> String) -> Converted {
    let [old, new] = [before, after].map(|brush| from_snapshot(brush, &recipe.id, &recipe.name, recipe.tool, picture));
    let left_out = new.left_out.into_iter().filter(|what| !old.left_out.contains(what)).collect();
    let (old, new) = (old.recipe, new.recipe);
    let mut out = recipe.clone();
    if old.second != new.second { out.second = new.second; }
    if old.second_color != new.second_color { out.second_color = new.second_color; }
    if old.main.engine == new.main.engine {
        put_changes(&mut out.main.settings, &old.main.settings, &new.main.settings);
        put_changes(&mut out.main.procreate, &old.main.procreate, &new.main.procreate);
        put_changes(&mut out.main.curves, &old.main.curves, &new.main.curves);
        if old.main.texture != new.main.texture { out.main.texture = new.main.texture; }
        put_rules(&mut out.main.rules, &old.main.rules, &new.main.rules);
        let (old, new) = (old.main.tip, new.main.tip);
        if old.second_color != new.second_color { out.main.tip.second_color = new.second_color; }
        if (old.shape, old.order, &old.images) != (new.shape, new.order, &new.images) {
            (out.main.tip.shape, out.main.tip.order, out.main.tip.images) = (new.shape, new.order, new.images);
        }
    } else {
        out.main = Part { id: out.main.id, ..new.main };
    }
    Converted { recipe: out.canonical(), left_out }
}

pub fn differences(a: &Recipe, b: &Recipe) -> Vec<String> {
    let (x, y) = (&a.main, &b.main);
    let settings = changes(&x.settings, &y.settings).chain(changes(&x.procreate, &y.procreate)).chain(changes(&x.curves, &y.curves));
    let mut rules: Vec<_> = y.rules.iter().collect();
    let gone = x.rules.iter().filter(|rule| rules.iter().position(|other| same(rule, other)).map(|at| rules.remove(at)).is_none()).collect::<Vec<_>>();
    let rules = gone.into_iter().chain(rules).map(|rule| format!("{} by {}", rule.target, rule.by().map_or("always", |input| input.id())));
    let rest = [(x.tip != y.tip, "tip"), (x.texture != y.texture, "texture"), (a.second_color != b.second_color, "second color")];
    settings.map(str::to_owned).chain(rules).chain(rest.into_iter().filter(|(differs, _)| *differs).map(|(_, what)| what.to_owned())).collect()
}

fn same(a: &Rule, b: &Rule) -> bool {
    let steady = |rule: &Rule| match rule.effect { Effect::Value(v) => Some(v), Effect::Driven(_, [low, high]) => (low == high).then_some(low) };
    let effect = if steady(a).is_some() && steady(a) == steady(b) { &b.effect } else { &a.effect };
    Rule { id: b.id.clone(), effect: effect.clone(), ..a.clone() } == *b
}

fn changes<'a, V: PartialEq>(old: &'a BTreeMap<&'static str, V>, new: &'a BTreeMap<&'static str, V>) -> impl Iterator<Item = &'static str> + 'a {
    old.keys().chain(new.keys().filter(|id| !old.contains_key(*id))).filter(|id| old.get(*id) != new.get(*id)).copied()
}

fn put_changes<V: Clone + PartialEq>(out: &mut BTreeMap<&'static str, V>, old: &BTreeMap<&'static str, V>, new: &BTreeMap<&'static str, V>) {
    for id in changes(old, new) {
        match new.get(id) { Some(value) => { out.insert(id, value.clone()); } None => { out.remove(id); } }
    }
}

fn put_rules(out: &mut Vec<Rule>, old: &[Rule], new: &[Rule]) {
    let place = |rule: &Rule| (rule.target, rule.by());
    let mut added: Vec<_> = new.iter().collect();
    let gone: Vec<_> = old.iter().filter(|old| added.iter().position(|new| same(old, new)).map(|at| added.remove(at)).is_none()).collect();
    for old in gone {
        let new = added.iter().position(|new| place(new) == place(old)).map(|at| added.remove(at));
        let exact = out.iter().position(|rule| same(rule, old));
        let picked = |at: usize, rule: &Rule| exact.map_or(place(rule) == place(old), |exact| exact == at);
        match new {
            Some(new) => for (_, rule) in out.iter_mut().enumerate().filter(|(at, rule)| picked(*at, rule)) { put_rule(rule, old, new); },
            None => { let mut at = 0..; out.retain(|rule| !picked(at.next().unwrap_or_default(), rule)); }
        }
    }
    for rule in added {
        let id = format!("{}-{}", rule.by().map_or("always", |input| input.id()), rule.target);
        let id = std::iter::once(id.clone()).chain((2..).map(|n| format!("{id}-{n}"))).find(|id| out.iter().all(|rule| rule.id != *id));
        out.push(Rule { id: id.unwrap_or_default(), ..rule.clone() });
    }
}

fn put_rule(rule: &mut Rule, old: &Rule, new: &Rule) {
    if old.how != new.how { rule.how = new.how; }
    match (&mut rule.effect, &old.effect, &new.effect) {
        (Effect::Driven(response, out), Effect::Driven(old, old_out), Effect::Driven(new, new_out)) => {
            if old.range != new.range { response.range = new.range; }
            if old.curve != new.curve { response.curve = new.curve.clone(); }
            if old_out != new_out { *out = *new_out; }
        }
        (effect, _, new) => *effect = new.clone(),
    }
}
