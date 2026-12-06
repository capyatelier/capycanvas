use ctk_runtime::lifecycle::Lifecycle;

const ON_START: i32 = 1;
const ON_RESUME: i32 = 2;
const ON_PAUSE: i32 = 3;
const ON_STOP: i32 = 4;

pub(crate) fn from_activity(callback: i32) -> Option<Lifecycle> {
    match callback {
        ON_RESUME => Some(Lifecycle::Active),
        ON_START | ON_PAUSE => Some(Lifecycle::Inactive),
        ON_STOP => Some(Lifecycle::Hidden),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mob_2_activity_callbacks_become_window_lifecycle_states() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        assert_eq!([1, 2, 3, 4, 0].map(super::from_activity), [Some(Inactive), Some(Active), Some(Inactive), Some(Hidden), None]);
    }
}
