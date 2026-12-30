use super::Reader;
use super::super::{FALLING_CURVE, FLATTEST_TIP, LINEAR_CURVE, input_curves, normalize_capy_curve, sampled_effect, stamp_brush_base};
use layer_core::recipe::{Curve, Effect, How, Input, Response, Rule, When};
use layer_psd::clip::strokes::curve_at;
use layer_ui::{CurveOverrides, PenInput};
use std::collections::BTreeMap;

const CURVE_POINT_LIMIT: u32 = 64;
const TAPER_TARGET_LIMIT: u32 = 64;
const SIZE_TAPER_TARGET: u32 = 1001;
const STRAIGHT_RESPONSE: [(f32, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

#[derive(Clone, Copy)]
pub(super) enum Dynamic { Pressure, Tilt, Motion, Random }

impl Dynamic {
    pub(super) fn bit(self) -> u32 { 0x10 << self as u32 }

    pub(super) fn drives(self, bits: i64) -> bool { bits & i64::from(self.bit()) != 0 }
}

pub(super) struct Effector { pub(super) drivers: u32, pub(super) floors: [i32; 4], tilt_max: i32, pub(super) curves: [Option<Vec<(f32, f32)>>; 2] }

impl Effector {
    pub(super) fn read(blob: &[u8]) -> Option<Self> {
        let [size, _, drivers, pressure, tilt, motion, random, _, pressure_curve, tilt_curve] = Reader::new(blob).words()?;
        let size = size as usize;
        if !matches!(size, 40 | 44 | 48) || size > blob.len() { return None; }
        let tilt_max = if size >= 44 {
            Reader::new(&blob[40..]).words::<1>().map_or(100, |[word]| word as i32)
        } else {
            100
        };
        let mut curves = [None, None];
        let mut records = Reader::new(&blob[size..]);
        for (dynamic, length) in [(Dynamic::Pressure, pressure_curve), (Dynamic::Tilt, tilt_curve)] {
            if length == 0 { continue; }
            let shaped = records.take(length as usize).and_then(curve_record).and_then(|raw| match dynamic {
                Dynamic::Pressure => bent_curve(&raw).or_else(|| tidy_curve(raw)),
                _ => tidy_curve(raw),
            });
            let Some(points) = shaped else { break };
            curves[dynamic as usize] = Some(points);
        }
        Some(Self { drivers, floors: [pressure, tilt, motion, random].map(|floor| floor as i32), tilt_max, curves })
    }

    pub(super) fn floor(&self, dynamic: Dynamic) -> Option<f32> {
        dynamic.drives(self.drivers.into()).then(|| self.floors[dynamic as usize].clamp(0, 100) as f32 / 100.0)
    }

    pub(super) fn tilt(&self, base: &'static str) -> Option<TiltRule> {
        Dynamic::Tilt.drives(self.drivers.into()).then(|| TiltRule {
            base,
            least_pct: self.floors[Dynamic::Tilt as usize].clamp(0, 100),
            most_pct: self.tilt_max.clamp(0, 10000),
            curve: self.curves[Dynamic::Tilt as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE).to_vec(),
        })
    }

    pub(super) fn only_pressure(&self) -> bool { self.drivers & !Dynamic::Pressure.bit() == 0 }

    pub(super) fn under_pressure(&self) -> Option<Vec<(f32, f32)>> {
        let floor = self.floor(Dynamic::Pressure).filter(|floor| *floor < 1.0)?;
        let drawn = self.curves[Dynamic::Pressure as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE);
        let line = |x: f32| (x, drawn[0].1 + (drawn[drawn.len() - 1].1 - drawn[0].1) * x);
        let drawn = if drawn.len() > 2 { drawn.to_vec() } else { (0..16).map(|i| line(i as f32 / 15.0)).collect() };
        Some(drawn.into_iter().map(|(x, y)| (x, floor + (1.0 - floor) * y)).collect())
    }

    pub(super) fn random_floor_alone(&self) -> Option<i32> { (self.drivers == Dynamic::Random.bit()).then_some(self.floors[Dynamic::Random as usize]) }
}

fn curve_record(record: &[u8]) -> Option<Vec<(f64, f64)>> {
    let mut fields = Reader::new(record);
    let [12, count @ 2..=CURVE_POINT_LIMIT, 16] = fields.words()? else { return None };
    let (values, []) = fields.rest.as_chunks::<8>() else { return None };
    let (points, []) = values.as_chunks::<2>() else { return None };
    if points.len() != count as usize { return None; }
    points.iter().map(|&[x, y]| {
        let (x, y) = (f64::from_be_bytes(x), f64::from_be_bytes(y));
        (x.is_finite() && y.is_finite()).then_some((x, y))
    }).collect()
}

fn bent_curve(raw: &[(f64, f64)]) -> Option<Vec<(f32, f32)>> {
    let points: Vec<[f64; 2]> = raw.iter().map(|&(x, y)| [x, y]).collect();
    (points.len() > 2 && points[0][0] == 0.0 && points[points.len() - 1][0] == 1.0
        && points.windows(2).all(|pair| pair[0][0] < pair[1][0]) && points.iter().all(|point| (0.0..=1.0).contains(&point[1])))
        .then(|| (0..16).map(|i| f64::from(i) / 15.0).map(|x| (x as f32, curve_at(&points, x) as f32)).collect())
}

fn tidy_curve(raw: Vec<(f64, f64)>) -> Option<Vec<(f32, f32)>> {
    let unit = |v: f64| v.clamp(0.0, 1.0) as f32;
    let mut by_x: Vec<(f32, f32)> = raw.into_iter().map(|(x, y)| (unit(x), unit(y))).collect();
    by_x.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kept: Vec<(f32, f32)> = Vec::with_capacity(by_x.len());
    for point in by_x {
        if kept.last().is_none_or(|last| point.0 > last.0) { kept.push(point); }
    }
    (kept.len() > 1).then_some(kept)
}

struct TaperTarget { id: u32, enabled: bool, percent: u32 }

fn taper_targets(blob: &[u8]) -> Option<(u32, Vec<TaperTarget>)> {
    let [first, declared, 12] = Reader::new(blob).words()? else { return None };
    let mut records = Reader::new(blob.get(first as usize..)?);
    let targets = (0..declared.min(TAPER_TARGET_LIMIT))
        .map_while(|_| records.words().map(|[id, enabled, percent]| TaperTarget { id, enabled: enabled != 0, percent }))
        .collect();
    Some((declared, targets))
}

pub(super) fn size_taper(blob: &[u8]) -> Option<f32> {
    let (_, targets) = taper_targets(blob)?;
    let strongest = targets.iter().filter(|t| t.enabled && t.id == SIZE_TAPER_TARGET).map(|t| t.percent.min(100)).max()?;
    Some(strongest as f32 / 100.0)
}

pub(super) fn ends_change_nothing(blob: &[u8]) -> bool {
    taper_targets(blob).is_some_and(|(declared, targets)| (1..=TAPER_TARGET_LIMIT).contains(&declared) && targets.len() == declared as usize
        && targets.iter().any(|t| t.id == SIZE_TAPER_TARGET) && targets.iter().all(|t| !t.enabled))
}

type Responses = Vec<(u8, PenInput, &'static str, Vec<[f32; 2]>)>;

#[derive(Debug, PartialEq)]
pub(super) struct TiltRule {
    base: &'static str,
    pub(super) least_pct: i32,
    pub(super) most_pct: i32,
    curve: Vec<(f32, f32)>,
}

pub(super) struct Draft {
    pub(super) settings: BTreeMap<String, f32>,
    responses: Responses,
    tilt_rules: Vec<TiltRule>,
}

impl Draft {
    pub(super) fn new() -> Self {
        Self { settings: stamp_brush_base(), responses: Vec::new(), tilt_rules: Vec::new() }
    }

    pub(super) fn get(&self, key: &str) -> Option<f32> { self.settings.get(key).copied() }

    pub(super) fn set(&mut self, key: &str, value: f32) { self.settings.insert(key.into(), value); }

    pub(super) fn set_all<const COUNT: usize>(&mut self, values: [(&str, f32); COUNT]) {
        self.settings.extend(values.map(|(key, value)| (key.into(), value)));
    }

    pub(super) fn forget(&mut self, starts: &[&str]) {
        let gone = |key: &str| starts.iter().any(|start| key.starts_with(start));
        self.settings.retain(|key, _| !gone(key));
        self.responses.retain(|response| !gone(response.2));
        self.tilt_rules.retain(|rule| !gone(&format!("{}@tilt", rule.base)));
    }

    pub(super) fn follow(&mut self, base: &'static str, eff: &Effector, priority: u8) {
        for (input, dynamic) in [(PenInput::Pressure, Dynamic::Pressure), (PenInput::Speed, Dynamic::Motion)] {
            let Some(floor) = eff.floor(dynamic) else { continue };
            let key = format!("{base}@{}", input.key());
            let amount = (1.0 - floor).clamp(0.0, 1.0);
            self.settings.insert(key.clone(), amount);
            if amount > 0.0 && let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) {
                let curve = match dynamic {
                    Dynamic::Motion => FALLING_CURVE.to_vec(),
                    _ => {
                        let drawn = eff.curves.get(dynamic as usize).and_then(Option::as_deref).unwrap_or(&STRAIGHT_RESPONSE);
                        normalize_capy_curve(drawn).unwrap_or_else(|| LINEAR_CURVE.to_vec())
                    }
                };
                self.responses.push((priority, input, key, curve));
            }
        }
        if let Some(rule) = eff.tilt(base) {
            self.tilt_rules.push(rule);
        }
        if let Some(r) = eff.floor(Dynamic::Random) {
            let amt = (1.0 - r).clamp(0.0, 1.0);
            if base != "size" || amt > 0.0 {
                self.settings.insert(format!("{base}@random"), amt);
            }
        }
    }

    pub(super) fn follow_pressure(&mut self, base: &'static str, shares: &[(f32, f32)]) {
        let (least, most) = shares.iter().fold((f32::INFINITY, 0.0f32), |(least, most), &(_, y)| (least.min(y), most.max(y)));
        self.settings.insert(base.into(), most);
        if most <= least { return; }
        let key = format!("{base}@pressure");
        self.settings.insert(key.clone(), (most - least) / most);
        let Some(layer_ui::BrushCurveKey::Setting(key)) = layer_ui::BrushCurveKey::parse(&key) else { return };
        let curve: Vec<_> = shares.iter().map(|&(x, y)| (x, (y - least) / (most - least))).collect();
        self.responses.push((5, PenInput::Pressure, key, normalize_capy_curve(&curve).unwrap_or_else(|| LINEAR_CURVE.to_vec())));
    }

    pub(super) fn follow_tilt(&mut self, rule: Option<TiltRule>) { self.tilt_rules.extend(rule); }

    pub(super) fn tilt_rules(&self) -> impl Iterator<Item = Rule> {
        let base_roundness = self.get("roundness").unwrap_or(1.0);
        self.tilt_rules.iter().filter_map(move |rule| tilt_rule(rule, base_roundness))
    }

    pub(super) fn curves(&mut self) -> CurveOverrides {
        self.responses.sort_by_key(|response| response.0);
        [PenInput::Pressure, PenInput::Speed, PenInput::Random].into_iter()
            .flat_map(|input| {
                let shared = (input == PenInput::Random).then_some(LINEAR_CURVE.as_slice());
                input_curves(input, shared, self.responses.iter().filter(|r| r.1 == input).map(|r| (r.2, r.3.as_slice())))
            })
            .collect()
    }
}

fn tilt_rule(rule: &TiltRule, base_roundness: f32) -> Option<Rule> {
    let target = match rule.base {
        "opacity" => "stamp_opacity",
        "roundness" => "aspect",
        other => other,
    };
    let flipped_raw: Vec<(f32, f32)> = rule.curve.iter().map(|&(x, y)| (1.0 - x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))).collect();
    let flipped = normalize_capy_curve(&flipped_raw).unwrap_or_else(|| FALLING_CURVE.to_vec());
    if target == "aspect" {
        let (least, most) = (rule.least_pct as f32 / 100.0, rule.most_pct as f32 / 100.0);
        return sampled_effect(Input::Tilt, [0.0, 90.0], |t| {
            let share = least + (most - least) * layer_core::curve_value(&flipped, t).clamp(0.0, 1.0);
            base_roundness / (base_roundness * share).clamp(FLATTEST_TIP, 1.0)
        }).map(|effect| Rule { id: "tilt-aspect".into(), target: "aspect", how: How::Multiply, effect, when: When::new(), scale: None });
    }
    let (least, most) = (f64::from(rule.least_pct) / 100.0, f64::from(rule.most_pct) / 100.0);
    if (most - least).abs() <= 1e-6 {
        return ((least - 1.0).abs() > 1e-6).then(|| Rule {
            id: format!("tilt-{target}"), target, how: How::Multiply,
            effect: Effect::Value(least), when: When::new(), scale: None,
        });
    }
    let (out, points) = if most >= least {
        ([least, most], flipped)
    } else {
        ([most, least], flipped.into_iter().map(|[x, y]| [x, 1.0 - y]).collect())
    };
    let curve = (points != LINEAR_CURVE).then(|| Curve {
        points: points.into_iter().map(|[x, y]| [f64::from(x), f64::from(y)]).collect(),
        straight: false,
    });
    Some(Rule {
        id: format!("tilt-{target}"), target, how: How::Multiply,
        effect: Effect::Driven(Response { by: Input::Tilt, range: [0.0, 90.0], curve }, out),
        when: When::new(), scale: None,
    })
}

pub(super) fn spray_reach_rules(eff: &Effector, random_min: Option<f64>) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mul = |id: &str, by, curve, least| Rule {
        id: id.into(), target: "scatter_across", how: How::Multiply,
        effect: Effect::Driven(Response { by, range: [0.0, 1.0], curve }, [least, 1.0]),
        when: When::new(), scale: None,
    };
    if Dynamic::Pressure.drives(eff.drivers.into()) {
        let floor = f64::from(eff.floors[Dynamic::Pressure as usize].clamp(0, 100)) / 100.0;
        if (1.0 - floor).abs() > 1e-6 {
            let drawn = eff.curves[Dynamic::Pressure as usize].as_deref().unwrap_or(&STRAIGHT_RESPONSE);
            let points = normalize_capy_curve(drawn).unwrap_or_else(|| LINEAR_CURVE.to_vec());
            let curve = (points != LINEAR_CURVE).then(|| Curve {
                points: points.into_iter().map(|[x, y]| [f64::from(x), f64::from(y)]).collect(),
                straight: false,
            });
            rules.push(mul("pressure-scatter_across", Input::Pressure, curve, floor));
        }
    }
    if let Some(least) = random_min && least < 100.0 {
        rules.push(mul("random-scatter_across", Input::Random, None, least / 100.0));
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::super::tests::be_words;
    use super::*;

    fn curve_bytes(points: &[(f64, f64)]) -> Vec<u8> {
        let mut out = be_words(&[12, points.len() as u32, 16]);
        out.extend(points.iter().flat_map(|&(x, y)| [x.to_be_bytes(), y.to_be_bytes()]).flatten());
        out
    }

    fn effector_bytes(drivers: u32, floors: [i32; 4], pressure: &[u8], tilt: &[u8]) -> Vec<u8> {
        let [p, t, m, r] = floors.map(|floor| floor as u32);
        let mut out = be_words(&[40, 0, drivers, p, t, m, r, 0, pressure.len() as u32, tilt.len() as u32]);
        out.extend_from_slice(pressure);
        out.extend_from_slice(tilt);
        out
    }

    #[test]
    fn effector_reads_floors_and_stops_at_the_first_unreadable_curve() {
        let pressure = curve_bytes(&[(1.5, 0.2), (0.5, 0.5), (1.2, 0.9), (0.0, 0.1)]);
        let tilt = curve_bytes(&[(0.0, 1.0), (1.0, 0.0)]);
        let broken = curve_bytes(&[(0.0, 1.0)]);
        let drivers = Dynamic::Pressure.bit() | Dynamic::Random.bit();

        let both = Effector::read(&effector_bytes(drivers, [20, 150, 0, -100], &pressure, &tilt)).unwrap();
        assert_eq!(both.curves, [Some(vec![(0.0, 0.1), (0.5, 0.5), (1.0, 0.2)]), Some(vec![(0.0, 1.0), (1.0, 0.0)])]);
        assert_eq!([Dynamic::Pressure, Dynamic::Tilt, Dynamic::Random].map(|d| both.floor(d)), [Some(0.2), None, Some(0.0)]);
        assert_eq!(both.tilt_max, 100);
        assert_eq!(both.random_floor_alone(), None);

        let after_broken = Effector::read(&effector_bytes(Dynamic::Random.bit(), [0; 4], &broken, &tilt)).unwrap();
        assert_eq!((after_broken.random_floor_alone(), after_broken.curves), (Some(0), [None, None]));
        let tilt_only = Effector::read(&effector_bytes(0, [0; 4], &[], &tilt)).unwrap();
        assert_eq!(tilt_only.curves, [None, Some(vec![(0.0, 1.0), (1.0, 0.0)])]);

        let mut oversized = effector_bytes(Dynamic::Tilt.bit(), [0, 25, 0, 0], &[], &[]);
        oversized[3] = 44;
        assert!(Effector::read(&oversized).is_none());
        oversized.extend(400u32.to_be_bytes());
        let extended = Effector::read(&oversized).unwrap();
        assert_eq!(extended.tilt("size"), Some(TiltRule { base: "size", least_pct: 25, most_pct: 400, curve: STRAIGHT_RESPONSE.to_vec() }));
        oversized[3] = 48;
        oversized.extend(0u32.to_be_bytes());
        assert_eq!(Effector::read(&oversized).unwrap().tilt_max, 400);
        oversized[3] = 42;
        assert!(Effector::read(&oversized).is_none());
    }

    #[test]
    fn taper_records_choose_the_strongest_enabled_size_target() {
        let targets = |records: &[[u32; 3]], declared: u32| {
            let mut out = be_words(&[12, declared, 12]);
            out.extend(records.iter().flat_map(|record| be_words(record)));
            out
        };
        let mixed = targets(&[[SIZE_TAPER_TARGET, 1, 40], [112, 1, 90], [SIZE_TAPER_TARGET, 1, 250], [SIZE_TAPER_TARGET, 0, 100]], 4);
        assert_eq!(size_taper(&mixed), Some(1.0));
        assert_eq!(size_taper(&targets(&[[112, 1, 90]], 1)), None);
        assert!(!ends_change_nothing(&mixed));

        let off = [[SIZE_TAPER_TARGET, 0, 100], [1021, 0, 100]];
        assert!(ends_change_nothing(&targets(&off, 2)));
        assert!(!ends_change_nothing(&targets(&off, 3)));
        assert_eq!(size_taper(&targets(&[[SIZE_TAPER_TARGET, 1, 30]], 3)), Some(0.3));
    }
}
