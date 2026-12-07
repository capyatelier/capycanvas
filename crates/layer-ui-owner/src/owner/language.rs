use std::sync::Arc;

use ctk_runtime::platform::JobLane;
use layer_ui::{LanguagePreference, LanguageRequest, LanguageTransition, Localizer, LocalizerPreparation};

use super::OwnerSender;
use crate::owner_state::OwnerMsg;

const PREPARATION_STEPS: usize = 4;

pub(super) struct LanguageWork {
    transition: LanguageTransition,
    lane: JobLane,
    owner: OwnerSender,
}

impl LanguageWork {
    pub(super) fn new(active: Arc<Localizer>, lane: JobLane, owner: OwnerSender) -> Self {
        Self { transition: LanguageTransition::new(active), lane, owner }
    }

    pub(super) fn request(&mut self, preference: LanguagePreference, languages: &[String]) {
        let tags: Vec<&str> = languages.iter().map(String::as_str).collect();
        if let Some(request) = self.transition.request(preference, &tags) {
            prepare(self.lane.clone(), self.owner.clone(), request, LocalizerPreparation::new(request.language));
        }
    }

    pub(super) fn prepared(&mut self, request: LanguageRequest, localization: Arc<Localizer>) -> bool {
        self.transition.prepared(request, localization)
    }

    pub(super) fn publish(&mut self, input_busy: bool) -> Option<Arc<Localizer>> {
        self.transition.publish(input_busy)
    }
}

fn prepare(lane: JobLane, owner: OwnerSender, request: LanguageRequest, mut preparation: LocalizerPreparation) {
    let next = lane.clone();
    lane.run(move || {
        if !preparation.step(PREPARATION_STEPS) {
            return prepare(next, owner, request, preparation);
        }
        if let Some(localization) = preparation.finish() {
            owner.send(OwnerMsg::LanguagePrepared(request, localization));
        }
    });
}
