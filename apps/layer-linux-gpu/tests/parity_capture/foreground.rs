use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Inactive,
    AwaitingPresentation,
    Ready,
}

impl State {
    pub(super) fn for_window(
        active: bool,
        geometry: Option<([u32; 2], f64)>,
        presented: Option<[u32; 2]>,
        expected: ([u32; 2], f64),
    ) -> Self {
        if !active { Self::Inactive }
        else if geometry == Some(expected) && presented == Some(expected.0) { Self::Ready }
        else { Self::AwaitingPresentation }
    }
}

pub(super) fn activate(
    state: impl Fn() -> State,
    request_activation: impl FnOnce(),
    timeout: Duration,
) -> Result<(), State> {
    let mut activation = Some(request_activation);
    let deadline = Instant::now() + timeout;
    loop {
        let current = state();
        if current == State::Ready { return Ok(()); }
        if current == State::Inactive && let Some(request) = activation.take() {
            request();
            continue;
        }
        if Instant::now() >= deadline { return Err(current); }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn configured_background_wrong_scale_and_unpresented_sizes_are_not_foreground_frames() {
        let size = [1440, 900];
        let target = (size, 1.0);
        assert_eq!(State::for_window(false, Some(target), Some(size), target), State::Inactive);
        assert_eq!(State::for_window(true, None, Some(size), target), State::AwaitingPresentation);
        assert_eq!(State::for_window(true, Some((size, 2.0)), Some(size), target), State::AwaitingPresentation);
        assert_eq!(State::for_window(true, Some(target), Some([1280, 800]), target), State::AwaitingPresentation);
        assert_eq!(State::for_window(true, Some(target), None, target), State::AwaitingPresentation);
        assert_eq!(State::for_window(true, Some(target), Some(size), target), State::Ready);
    }

    #[test]
    fn inactive_target_requires_activation_of_the_requested_surface_and_presentation() {
        for after in [State::Ready, State::Inactive, State::AwaitingPresentation] {
            let current = Cell::new(State::Inactive);
            let result = activate(|| current.get(), || current.set(after), Duration::ZERO);
            assert_eq!(result, if after == State::Ready { Ok(()) } else { Err(after) });
        }
        for active in [State::Ready, State::AwaitingPresentation] {
            let result = activate(|| active, || panic!("already active"), Duration::ZERO);
            assert_eq!(result, if active == State::Ready { Ok(()) } else { Err(active) });
        }
    }
}
