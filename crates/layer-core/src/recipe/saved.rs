use super::{Recipe, write};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SavedRecipe {
    text: Arc<str>,
}

impl SavedRecipe {
    pub fn text(&self) -> &str { &self.text }
}

impl From<&Recipe> for SavedRecipe {
    fn from(recipe: &Recipe) -> Self { Self { text: write(recipe).into() } }
}
