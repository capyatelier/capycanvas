use std::ops::Range;

pub const LATE_NS: u64 = 2_000_000;

pub fn batch_ranges(stroke_samples: &[usize]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for &samples in stroke_samples {
        let end = start + samples;
        ranges.push(start..start + 1);
        let mut first = start + 1;
        while first < end {
            ranges.push(first..(first + 2).min(end));
            first += 2;
        }
        start = end;
    }
    ranges
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub range: Range<usize>,
    pub deadline_ns: u64,
}

pub struct Pacer {
    batches: Vec<Release>,
    next: usize,
}

impl Pacer {
    pub fn new(sample_ns: &[u64], stroke_samples: &[usize]) -> Self {
        let batches = batch_ranges(stroke_samples)
            .into_iter()
            .map(|range| Release { deadline_ns: sample_ns[range.end - 1], range })
            .collect();
        Self { batches, next: 0 }
    }

    pub fn release(&mut self, now_ns: u64) -> Vec<Release> {
        let due = self.batches[self.next..].iter().take_while(|batch| batch.deadline_ns <= now_ns).count();
        let released = self.batches[self.next..self.next + due].to_vec();
        self.next += due;
        released
    }

    pub fn batches(&self) -> &[Release] {
        &self.batches
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.batches.get(self.next).map(|batch| batch.deadline_ns)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaceGate {
    pub sends: u64,
    pub late: u64,
    pub early: u64,
    pub worst_late_ns: u64,
}

impl PaceGate {
    pub fn record(&mut self, deadline_ns: u64, sent_ns: u64) {
        self.sends += 1;
        if sent_ns < deadline_ns {
            self.early += 1;
        }
        let late = sent_ns.saturating_sub(deadline_ns);
        self.worst_late_ns = self.worst_late_ns.max(late);
        if late > LATE_NS {
            self.late += 1;
        }
    }

    pub fn verdict(&self) -> Result<(), String> {
        if self.early > 0 {
            return Err(format!("{} of {} sends left before their deadline", self.early, self.sends));
        }
        if self.late * 100 > self.sends {
            return Err(format!("{} of {} sends were over 2 ms late (worst {:.2} ms)", self.late, self.sends, self.worst_late_ns as f64 / 1e6));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::gesture::slot_ns;

    #[test]
    fn the_down_goes_alone_moves_go_in_pairs_and_the_up_closes_the_stroke() {
        assert_eq!(batch_ranges(&[6]), [0..1, 1..3, 3..5, 5..6]);
        assert_eq!(batch_ranges(&[5]), [0..1, 1..3, 3..5]);
        assert_eq!(batch_ranges(&[2, 3]), [0..1, 1..2, 2..3, 3..5]);
    }

    #[test]
    fn batches_leave_when_their_last_sample_is_due() {
        let t0 = 1_000_000_000;
        let slots = [0, 1, 2, 3, 4, 40, 41, 42];
        let times = slots.map(|slot| t0 + slot_ns(slot));
        let mut pacer = Pacer::new(&times, &[5, 3]);
        assert_eq!(pacer.release(t0), [Release { range: 0..1, deadline_ns: t0 }]);
        assert_eq!(pacer.release(t0 + slot_ns(1)), []);
        assert_eq!(pacer.next_deadline(), Some(t0 + slot_ns(2)));
        assert_eq!(pacer.release(t0 + slot_ns(2)), [Release { range: 1..3, deadline_ns: t0 + slot_ns(2) }]);
        assert_eq!(pacer.release(t0 + slot_ns(4)), [Release { range: 3..5, deadline_ns: t0 + slot_ns(4) }]);
        assert_eq!(pacer.next_deadline(), Some(t0 + slot_ns(40)));
        assert_eq!(pacer.release(t0 + slot_ns(39)), []);
        assert_eq!(pacer.release(t0 + slot_ns(42) + 5), [
            Release { range: 5..6, deadline_ns: t0 + slot_ns(40) },
            Release { range: 6..8, deadline_ns: t0 + slot_ns(42) },
        ]);
        assert_eq!(pacer.next_deadline(), None);
        assert_eq!(pacer.release(u64::MAX), []);
    }

    #[test]
    fn the_gate_fails_any_early_send_and_more_than_one_percent_late() {
        let mut gate = PaceGate::default();
        for i in 0..200 {
            gate.record(i * 10, i * 10 + 1_000_000);
        }
        gate.record(5_000, 5_000 + LATE_NS);
        assert!(gate.verdict().is_ok());
        gate.record(6_000, 6_000 + LATE_NS + 1);
        gate.record(7_000, 7_000 + 3 * LATE_NS);
        assert_eq!((gate.late, gate.worst_late_ns), (2, 3 * LATE_NS));
        assert!(gate.verdict().is_ok());
        gate.record(8_000, 8_000 + 3 * LATE_NS);
        assert!(gate.verdict().unwrap_err().contains("3 of 204 sends were over 2 ms late"));
        let mut early = PaceGate::default();
        early.record(10, 9);
        assert!(early.verdict().unwrap_err().contains("before their deadline"));
    }
}
