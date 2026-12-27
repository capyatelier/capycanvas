use super::table::{
    self, Engines, Fact, MIXING, Need, ORDER_NEEDS, RETOUCH_NEEDS, RETOUCH_TOOL_NEEDS, RETOUCH_TOOLS, SECOND_COLOR_NEEDS, Setting,
    TEXTURE_COLOR_NEEDS, TEXTURE_NEEDS, TIP_SECOND_COLOR_NEEDS, Value, WEIGHT_NEEDS,
};
use super::forgive::Piece;
use super::{Engine, Mistake, Part, PictureColor, Recipe, TipOrder, Tool};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Subject {
    Setting(&'static str),
    RulesOn(&'static str),
    Texture,
    TextureColor,
    SecondColor,
    TipSecondColor,
    Order,
    Weight,
    Engine,
    Tool,
}

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub recipe: &'a Recipe,
    pub part: &'a Part,
}

impl Need {
    pub fn asleep(&self) -> bool {
        let slides = |fact: &Fact| matches!(fact, Fact::On(_) | Fact::Off(_) | Fact::Above(_) | Fact::Mixes(_) | Fact::RuleBy(..));
        match self {
            Self::One(fact) => slides(fact),
            Self::Any(ways) => ways.iter().copied().flatten().any(slides),
            Self::Strict(_) => false,
        }
    }

    pub fn ways(&self) -> Vec<Vec<Fact>> {
        match self {
            Self::One(fact) | Self::Strict(fact) => vec![vec![*fact]],
            Self::Any(ways) => ways.iter().map(|way| way.to_vec()).collect(),
        }
    }
}

impl<'a> View<'a> {
    pub fn parts(recipe: &'a Recipe) -> impl Iterator<Item = Self> {
        std::iter::once(&recipe.main).chain(recipe.second.as_ref().map(|second| &second.part)).map(move |part| Self { recipe, part })
    }

    pub(super) fn is_main(&self) -> bool { std::ptr::eq(self.part, &self.recipe.main) }

    fn ruled(&self, id: &str) -> bool { self.part.all_rules().any(|rule| rule.target == id) }

    fn used(&self, id: &str) -> bool { self.part.settings.get(id).is_some_and(|v| Some(*v) != table::default_of(id)) || self.ruled(id) }

    fn is_word(&self, id: &str, words: &[&str]) -> bool { matches!(self.part.setting(id), Value::Word(word) if words.contains(&word)) }

    pub fn mixes(&self) -> bool { self.part.tip.second_color.is_some() || MIXING.iter().any(|id| self.used(id)) }

    fn holds(&self, fact: &Fact) -> bool {
        let Self { recipe, part } = self;
        match *fact {
            Fact::Is(id, words) => self.is_word(id, words),
            Fact::Not(id, words) => !self.is_word(id, words),
            Fact::On(ids) => ids.iter().any(|id| self.used(id)),
            Fact::Off(ids) => !ids.iter().any(|id| self.used(id)),
            Fact::Above(id) => part.number(id) > 0.0 || self.ruled(id),
            Fact::Mixes(wanted) => self.mixes() == wanted,
            Fact::RuleBy(id, input) => part.all_rules().any(|rule| rule.target == id && rule.by() == Some(input)),
            Fact::Texture => part.texture.is_some(),
            Fact::SecondColor => recipe.second_color.is_some(),
            Fact::TipSecondColor => part.tip.second_color.is_some(),
            Fact::PictureSecondColor => {
                part.engine == Engine::Stamp
                    && !self.mixes()
                    && (part.tip.images.iter().any(|image| image.color == Some(PictureColor::SecondColor))
                        || part.texture.as_ref().is_some_and(|texture| texture.color == Some(PictureColor::SecondColor))
                            && self.is_word("grain_placement", &["follows_stroke"]))
            }
            Fact::PlainTip => part.tip.images.iter().all(|image| image.color.is_none()),
            Fact::Tip(shapes) => shapes.contains(&part.tip.shape),
            Fact::Images(least) => part.tip.images.len() >= least,
            Fact::RandomOrder => part.tip.order == Some(TipOrder::Random),
            Fact::Tool(tools) => tools.contains(&recipe.tool),
            Fact::NotTool(tools) => !tools.contains(&recipe.tool),
            Fact::OnEngine(engines) => engines & part.engine.bit() != 0,
        }
    }

    pub fn met(&self, need: &Need) -> bool {
        match need {
            Need::One(fact) | Need::Strict(fact) => self.holds(fact),
            Need::Any(ways) => ways.iter().any(|way| way.iter().all(|fact| self.holds(fact))),
        }
    }

    pub fn applies(&self, setting: &Setting) -> bool { setting.needs.iter().all(|need| need.asleep() || self.met(need)) }

    pub fn unmet(&self) -> Vec<(Subject, Need)> {
        let (engine, tip) = (self.part.engine, &self.part.tip);
        let mut found = Vec::new();
        let mut look = |there: bool, subject: Subject, needs: &[Need]| {
            if there { found.extend(needs.iter().filter(|need| !self.met(need)).map(|need| (subject, *need))); }
        };
        for setting in table::settings().filter_map(|s| s.on(engine)) {
            let id = setting.id;
            look(self.used(id), Subject::Setting(id), setting.needs);
            look(self.ruled(id), Subject::RulesOn(id), setting.rule_needs);
            for (word, needs) in setting.word_needs {
                look(self.part.settings.get(id) == Some(&Value::Word(word)), Subject::Setting(id), needs);
            }
        }
        look(self.part.texture.is_some() && engine != Engine::Procreate, Subject::Texture, TEXTURE_NEEDS);
        look(self.part.texture.as_ref().is_some_and(|texture| texture.color.is_some()), Subject::TextureColor, TEXTURE_COLOR_NEEDS);
        look(tip.second_color.is_some(), Subject::TipSecondColor, TIP_SECOND_COLOR_NEEDS);
        look(tip.order.is_some(), Subject::Order, ORDER_NEEDS);
        look(tip.images.iter().any(|image| image.weight.is_some()), Subject::Weight, WEIGHT_NEEDS);
        if self.is_main() {
            look(self.recipe.second_color.is_some(), Subject::SecondColor, SECOND_COLOR_NEEDS);
            look(engine == Engine::Retouch, Subject::Engine, RETOUCH_NEEDS);
            look(RETOUCH_TOOLS.contains(&self.recipe.tool), Subject::Tool, RETOUCH_TOOL_NEEDS);
        }
        found
    }

    fn place(&self, subject: Subject) -> String {
        let part = if self.is_main() { "$.parts[0]" } else { "$.parts[1]" };
        match subject {
            Subject::Setting(id) if self.part.settings.contains_key(id) => format!("{part}.settings.{id}"),
            Subject::Setting(_) | Subject::RulesOn(_) => format!("{part}.rules"),
            Subject::Texture => format!("{part}.texture"),
            Subject::TextureColor => format!("{part}.texture.images[0].color"),
            Subject::SecondColor => "$.colors.second".into(),
            Subject::TipSecondColor => format!("{part}.tip.second_color"),
            Subject::Order => format!("{part}.tip.order"),
            Subject::Weight => format!("{part}.tip.images"),
            Subject::Engine => format!("{part}.engine"),
            Subject::Tool => "$.tool".into(),
        }
    }
}

pub(super) fn mistakes(recipe: &Recipe) -> Vec<Mistake> { unmet(recipe, false) }

pub fn asleep(recipe: &Recipe) -> Vec<Mistake> { unmet(recipe, true) }

fn unmet(recipe: &Recipe, asleep: bool) -> Vec<Mistake> {
    View::parts(recipe)
        .flat_map(|view| {
            view.unmet().into_iter().filter(|(_, need)| need.asleep() == asleep).map(move |(subject, need)| {
                let name = match subject {
                    Subject::Setting(id) => format!("`{id}` "),
                    Subject::RulesOn(id) => format!("a rule on `{id}` "),
                    _ => String::new(),
                };
                let piece = match subject {
                    Subject::Setting(id) if view.part.settings.contains_key(id) => Piece::Place,
                    Subject::Setting(id) | Subject::RulesOn(id) => Piece::RulesOn(id),
                    Subject::Weight => Piece::Weights,
                    _ => Piece::Place,
                };
                Mistake::new(view.place(subject), format!("{name}needs {}", said(&need, view.part.engine.bit()))).of(piece)
            })
        })
        .collect()
}

pub(super) fn said(need: &Need, engines: Engines) -> String {
    let here = |way: &&Vec<Fact>| way.iter().all(|fact| !matches!(fact, Fact::OnEngine(mask) if mask & engines == 0));
    let ways = need.ways();
    let shown: Vec<_> = if ways.iter().any(|way| here(&way)) { ways.iter().filter(here).collect() } else { ways.iter().collect() };
    shown.iter().map(|way| way.iter().map(say).collect::<Vec<_>>().join(" and ")).collect::<Vec<_>>().join(" or ")
}

fn listed<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    words.into_iter().map(|word| format!("`{word}`")).collect::<Vec<_>>().join(" or ")
}

fn engines(mask: Engines) -> String { listed(Engine::ALL.iter().filter(|engine| mask & engine.bit() != 0).map(|engine| engine.id())) }

fn tools(tools: &[Tool]) -> String { listed(tools.iter().map(|tool| tool.id())) }

fn say(fact: &Fact) -> String {
    match *fact {
        Fact::Is(id, words) => format!("`{id}` {}", listed(words.iter().copied())),
        Fact::Not(id, words) => format!("`{id}` other than {}", listed(words.iter().copied())),
        Fact::On(ids) => format!("{} away from its default", listed(ids.iter().copied())),
        Fact::Off(ids) => format!("{} at its default", listed(ids.iter().copied())),
        Fact::Above(id) => format!("`{id}` above 0"),
        Fact::Mixes(true) => "a brush that mixes paint".into(),
        Fact::Mixes(false) => "a brush that doesn't mix paint".into(),
        Fact::RuleBy(id, input) => format!("a rule on `{id}` by `{}`", input.id()),
        Fact::Texture => "a texture".into(),
        Fact::SecondColor => "a second color in `colors`".into(),
        Fact::TipSecondColor => "`second_color` on the tip".into(),
        Fact::PictureSecondColor => "a tip or `follows_stroke` texture image with `color` `second_color` on a brush that doesn't mix paint".into(),
        Fact::PlainTip => "tip images without `color`".into(),
        Fact::Tip(shapes) => format!("a tip of shape {}", listed(shapes.iter().map(|shape| shape.id()))),
        Fact::Images(least) => format!("at least {least} tip images"),
        Fact::RandomOrder => "`order` `random`".into(),
        Fact::Tool(named) => format!("`tool` {}", tools(named)),
        Fact::NotTool(named) => format!("a `tool` other than {}", tools(named)),
        Fact::OnEngine(mask) => format!("`engine` {}", engines(mask)),
    }
}
