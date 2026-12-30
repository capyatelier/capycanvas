use super::GalleryBackendError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer { Whole, Remarked, Unfinished }

#[derive(Clone, Debug)]
pub struct Listing<T> {
    entries: Vec<T>,
    answer: Answer,
}

impl<T> From<Vec<T>> for Listing<T> {
    fn from(entries: Vec<T>) -> Self { Self { entries, answer: Answer::Whole } }
}

impl<T> Listing<T> {
    pub fn unfinished(entries: Vec<T>) -> Self { Self { entries, answer: Answer::Unfinished } }

    pub fn remarked(entries: Vec<T>) -> Self { Self { entries, answer: Answer::Remarked } }

    pub fn whole(self) -> Result<Vec<T>, GalleryBackendError> {
        if self.answer == Answer::Whole { Ok(self.entries) } else { Err(not_whole()) }
    }

    pub fn settled(self) -> Result<Vec<T>, GalleryBackendError> {
        if self.answer == Answer::Unfinished { Err(not_whole()) } else { Ok(self.entries) }
    }

    pub fn so_far(self) -> Vec<T> { self.entries }

    pub fn has(&self, wanted: impl FnMut(&T) -> bool) -> bool { self.entries.iter().any(wanted) }

    pub fn find(self, wanted: impl FnMut(&T) -> bool) -> Result<Option<T>, GalleryBackendError> {
        match self.entries.into_iter().find(wanted) {
            None if self.answer != Answer::Whole => Err(not_whole()),
            found => Ok(found),
        }
    }

    pub fn map<U>(self, change: impl FnOnce(Vec<T>) -> Vec<U>) -> Listing<U> {
        Listing { entries: change(self.entries), answer: self.answer }
    }
}

fn not_whole() -> GalleryBackendError {
    GalleryBackendError::Unreachable("The drawings folder isn't listed completely".into())
}
