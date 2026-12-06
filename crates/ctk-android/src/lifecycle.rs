use ctk_runtime::lifecycle::{Lifecycle, MemoryPressure};

const ON_START: i32 = 1;
const ON_RESUME: i32 = 2;
const ON_PAUSE: i32 = 3;
const ON_STOP: i32 = 4;
const TRIM_MEMORY_RUNNING_MODERATE: i32 = 5;
const TRIM_MEMORY_RUNNING_LOW: i32 = 10;
const TRIM_MEMORY_RUNNING_CRITICAL: i32 = 15;
const TRIM_MEMORY_MODERATE: i32 = 60;
const TRIM_MEMORY_COMPLETE: i32 = 80;

pub(crate) fn from_activity(callback: i32) -> Option<Lifecycle> {
    match callback {
        ON_RESUME => Some(Lifecycle::Active),
        ON_START | ON_PAUSE => Some(Lifecycle::Inactive),
        ON_STOP => Some(Lifecycle::Hidden),
        _ => None,
    }
}

pub(crate) fn from_trim(level: i32) -> Option<MemoryPressure> {
    match level {
        TRIM_MEMORY_RUNNING_CRITICAL => Some(MemoryPressure::Critical),
        level if level >= TRIM_MEMORY_COMPLETE => Some(MemoryPressure::Critical),
        TRIM_MEMORY_RUNNING_MODERATE | TRIM_MEMORY_RUNNING_LOW | TRIM_MEMORY_MODERATE => Some(MemoryPressure::Moderate),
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

    #[test]
    fn mob_2_only_critical_trims_are_critical_memory_pressure() {
        use ctk_runtime::lifecycle::MemoryPressure::{Critical, Moderate};
        assert_eq!([5, 10, 15, 20, 40, 60, 80].map(super::from_trim), [Some(Moderate), Some(Moderate), Some(Critical), None, None, Some(Moderate), Some(Critical)]);
    }
}
