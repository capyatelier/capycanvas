use super::table::grain;
use super::{Curve, Effect, How, Input, Response, Rule, When};
use crate::BrushSnapshot;

pub(super) struct Law {
    pub place: fn(&mut BrushSnapshot) -> &mut f32,
    pub neutral: f32,
    pub on_the_slider: bool,
    pub rule: fn(f64) -> Rule,
    amount: fn([f64; 2]) -> f64,
}

const LEAST_ATTACK: f64 = 0.15;
const ATTACK_POINTS: usize = 24;

pub(super) const LAWS: [Law; 7] = [
    Law { place: |b| &mut b.wet_mix.attack, neutral: 1.0, on_the_slider: false, rule: attack, amount: |[_, full]| (full - LEAST_ATTACK) / (1.0 - LEAST_ATTACK) },
    Law {
        place: |b| &mut grain(b).spread_with_pressure, neutral: 0.0, on_the_slider: false, amount: |[_, full]| 2.0 * (full - 1.0),
        rule: |v| driven("spread", "grain_texture_width", How::Multiply, Input::Pressure, [1.0 - v / 2.0, 1.0 + v / 2.0]),
    },
    Law {
        place: |b| &mut b.deform.pressure, neutral: 0.0, on_the_slider: true, amount: |[rest, _]| 1.0 - rest,
        rule: |v| driven("press", "strength", How::Multiply, Input::Pressure, [1.0 - v, 1.0]),
    },
    Law {
        place: |b| &mut b.color_dynamics.stroke_hue_jitter, neutral: 0.0, on_the_slider: false, amount: |[_, most]| most,
        rule: |v| driven("stroke-hue", "hue_shift", How::Add, Input::StrokeRandom, [-v, v]),
    },
    Law {
        place: |b| &mut b.color_dynamics.stroke_saturation_jitter, neutral: 0.0, on_the_slider: false, amount: |[_, most]| most,
        rule: |v| driven("stroke-saturation", "saturation_shift", How::Add, Input::StrokeRandom, [-v, v]),
    },
    Law {
        place: |b| &mut b.color_dynamics.stroke_lightness_jitter, neutral: 0.0, on_the_slider: false, amount: |[_, most]| most,
        rule: |v| driven("stroke-lightness", "lightness_shift", How::Add, Input::StrokeRandom, [-v, v]),
    },
    Law {
        place: |b| &mut b.color_dynamics.stroke_secondary_jitter, neutral: 0.0, on_the_slider: false, amount: |[_, most]| most,
        rule: |v| driven("stroke-second-color", "second_color_mix", How::Add, Input::StrokeRandom, [0.0, v]),
    },
];

impl Law {
    pub fn amount_in(&self, rule: &Rule) -> Option<f32> {
        let amount = if let Effect::Driven(_, out) = &rule.effect { (self.amount)(*out) as f32 } else { 0.0 };
        let said = (self.rule)(shortest(amount));
        (amount != self.neutral && said == Rule { id: said.id.clone(), ..rule.clone() }).then_some(amount)
    }
}

fn driven(id: &str, target: &'static str, how: How, by: Input, out: [f64; 2]) -> Rule {
    let effect = Effect::Driven(Response { by, range: Response::FULL, curve: None }, out.map(|v| rounded(v, 9) + 0.0));
    Rule { id: id.into(), target, how, effect, when: When::new(), scale: None }
}

fn attack(v: f64) -> Rule {
    let mut rule = driven("attack", "charge", How::Multiply, Input::Pressure, [LEAST_ATTACK, LEAST_ATTACK + (1.0 - LEAST_ATTACK) * v]);
    if v == 0.0 { return Rule { effect: Effect::Value(LEAST_ATTACK), ..rule }; }
    let steps = (ATTACK_POINTS - 2) as f64;
    let rising = (0..ATTACK_POINTS - 1).map(|i| 8191_f64.powf(i as f64 / steps - 1.0)).map(|x| [rounded(x, 7), rounded(x.powf(1.0 - v), 7)]);
    if let Effect::Driven(response, _) = &mut rule.effect {
        response.curve = Some(Curve { points: std::iter::once([0.0; 2]).chain(rising).collect(), straight: false });
    }
    rule
}

fn rounded(v: f64, decimals: usize) -> f64 { format!("{v:.decimals$}").parse().expect("a written number") }

pub(super) fn shortest(v: f32) -> f64 { format!("{v}").parse::<f64>().expect("a written number") + 0.0 }

pub(super) fn shortest_where(near: f64, fits: impl Fn(f64) -> bool) -> f64 {
    let written = (0..17).map(|digits| format!("{near:.digits$e}").parse().expect("a written number"));
    std::iter::once(0.0).chain(written).find(|v| fits(*v)).unwrap_or(near)
}
