use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChooserMode {
    Open { multiple: bool },
    Save { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: Arc<str>,
    pub extensions: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChooserRequest {
    pub mode: FileChooserMode,
    pub title: Arc<str>,
    pub accept_label: Arc<str>,
    pub filters: Vec<FileFilter>,
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChoice {
    Selected(Vec<PathBuf>),
    Cancelled,
}

impl FileChoice {
    pub fn first(self) -> Option<PathBuf> {
        match self {
            Self::Selected(paths) => paths.into_iter().next(),
            Self::Cancelled => None,
        }
    }
}
