use std::time::{Duration, Instant};

pub fn wait_until(timeout: Duration, step: &dyn Fn(), mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        step();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    const WALL_CLOCK: [&str; 3] = ["sleep(", "Instant::now", "SystemTime::now"];

    fn wall_clock_lines(source: &str) -> Vec<String> {
        source.lines().enumerate()
            .filter(|(_, line)| WALL_CLOCK.iter().any(|call| line.contains(call)))
            .map(|(number, line)| format!("{}: {}", number + 1, line.trim()))
            .collect()
    }

    #[test]
    fn test_2_journeys_and_resize_read_wall_time_only_through_the_wait_helper() {
        for (file, source) in [("tests/headless_journeys.rs", include_str!("../tests/headless_journeys.rs")), ("src/resize.rs", include_str!("resize.rs"))] {
            assert_eq!(wall_clock_lines(source), Vec::<String>::new(), "{file} must wait through layer_ui_driver::wait::wait_until");
        }
    }
}
