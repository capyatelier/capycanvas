use super::{Engine, PictureUse, Reading, Recipe, Tool, image_names, read_saved, write};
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

    fn id_text(&self) -> Option<&str> {
        #[derive(Deserialize)]
        struct Named<'a> { id: &'a str }
        serde_json::from_str::<Named>(&self.text).ok().map(|named| named.id)
    }

    pub fn id(&self) -> Option<PortableId> { self.id_text()?.parse().ok() }

    pub fn with_id(&self, id: PortableId) -> Option<Self> {
        let old = self.id_text()?;
        let start = old.as_ptr().addr() - self.text.as_ptr().addr();
        Some(Self { text: format!("{}{id}{}", &self.text[..start], &self.text[start + old.len()..]).into() })
    }

    pub fn tool(&self) -> Option<Tool> {
        #[derive(Deserialize)]
        struct Used<'a> { tool: &'a str }
        Tool::from_id(serde_json::from_str::<Used>(&self.text).ok()?.tool)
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
        found.extend(others.into_iter().map(|name| (PictureUse::Opaque, name)));
        found
    }

    pub fn is_readable(&self) -> bool { !matches!(read_saved(self.text.as_bytes(), ""), Reading::Mistakes(_)) }

    pub fn read(&self, name: &str) -> Option<Recipe> {
        if let Reading::Recipe(recipe) = read_saved(self.text.as_bytes(), name) { Some(*recipe) } else { None }
    }

    pub fn uses_picture_color(&self) -> bool {
        self.read("").is_some_and(|recipe| {
            recipe.main.tip.images.iter().any(|image| image.color.is_some())
                || recipe.main.texture.as_ref().is_some_and(|texture| texture.color.is_some())
        })
    }
}

impl From<String> for SavedRecipe {
    fn from(text: String) -> Self { Self { text: text.into() } }
}

impl TryFrom<&Recipe> for SavedRecipe {
    type Error = &'static str;

    fn try_from(recipe: &Recipe) -> Result<Self, Self::Error> {
        let Reading::Recipe(readable) = read_saved(write(recipe).as_bytes(), &recipe.name) else { return Err("This brush is too large to save") };
        Ok(write(&readable).into())
    }
}
