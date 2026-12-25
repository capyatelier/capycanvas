use super::{Engine, PictureUse, Reading, Recipe, image_names, read_saved, write};
use crate::authored::PortableId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SavedRecipe {
    text: Arc<str>,
}

impl SavedRecipe {
    pub fn text(&self) -> &str { &self.text }

    pub fn id(&self) -> Option<PortableId> {
        #[derive(Deserialize)]
        struct Named { id: PortableId }
        serde_json::from_str::<Named>(&self.text).ok().map(|named| named.id)
    }

    pub fn engine(&self) -> Option<Engine> {
        #[derive(Deserialize)]
        struct Painted<'a> { #[serde(borrow)] parts: Vec<Part<'a>> }
        #[derive(Deserialize)]
        struct Part<'a> { engine: &'a str }
        Engine::from_id(serde_json::from_str::<Painted>(&self.text).ok()?.parts.first()?.engine)
    }

    pub fn pictures(&self) -> BTreeSet<(PictureUse, String)> {
        let recipe = self.read("");
        let mut found: BTreeSet<_> = recipe.iter().flat_map(Recipe::pictures).map(|(kind, name)| (kind, name.to_owned())).collect();
        let mut others = serde_json::from_str(&self.text).map_or_default(|json| image_names(&json));
        others.retain(|name| !found.iter().any(|(_, known)| known == name));
        found.extend(others.into_iter().flat_map(|name| [(PictureUse::Tip, name.clone()), (PictureUse::Texture, name)]));
        found
    }

    pub fn read(&self, name: &str) -> Option<Recipe> {
        if let Reading::Recipe(recipe) = read_saved(self.text.as_bytes(), name) { Some(*recipe) } else { None }
    }
}

impl From<&Recipe> for SavedRecipe {
    fn from(recipe: &Recipe) -> Self { Self { text: write(recipe).into() } }
}
