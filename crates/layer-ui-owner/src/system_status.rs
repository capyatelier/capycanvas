use crate::{HostServices, OwnerMsg, OwnerSender};
use ctk_runtime::platform::{JobLane, Outcome};
use layer_ui_kit::components::header::SystemStatus;
use std::sync::Arc;
use std::time::Duration;

pub(crate) type StatusSample = Option<(SystemStatus, Duration)>;

pub(crate) struct StatusSampler {
    schedule: StatusSchedule,
    lane: JobLane,
    services: Arc<dyn HostServices>,
    owner: OwnerSender,
}

#[derive(Default)]
struct StatusSchedule {
    visible: bool,
    live_ink: bool,
    sampling: bool,
    stopped: bool,
    due_ns: u64,
    last: Option<SystemStatus>,
}

#[derive(Debug, PartialEq, Eq)]
enum StatusStep {
    Idle,
    At(u64),
    Sample,
}

impl StatusSampler {
    pub fn new(lane: JobLane, services: Arc<dyn HostServices>, owner: OwnerSender) -> Self {
        Self { schedule: StatusSchedule::default(), lane, services, owner }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.schedule.set_visible(visible);
    }

    pub fn set_live_ink(&mut self, live_ink: bool) {
        self.schedule.set_live_ink(live_ink);
    }

    pub fn sampled(&mut self, now_ns: u64, sample: StatusSample) -> Option<SystemStatus> {
        self.schedule.sampled(now_ns, sample)
    }

    pub fn poll(&mut self, now_ns: u64) -> Option<u64> {
        match self.schedule.next(now_ns) {
            StatusStep::Idle => None,
            StatusStep::At(deadline_ns) => Some(deadline_ns),
            StatusStep::Sample => {
                let (services, owner) = (self.services.clone(), self.owner.clone());
                self.lane.request(|| false, move || services.system_status(), move |outcome| {
                    owner.send(OwnerMsg::SystemStatusSampled(match outcome {
                        Outcome::Done(sample) => sample,
                        Outcome::Cancelled | Outcome::Failed(_) => None,
                    }));
                });
                None
            }
        }
    }
}

impl StatusSchedule {
    fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.last = None;
            self.due_ns = 0;
        }
    }

    fn set_live_ink(&mut self, live_ink: bool) {
        if self.live_ink != live_ink {
            self.live_ink = live_ink;
            self.due_ns = 0;
        }
    }

    fn next(&mut self, now_ns: u64) -> StatusStep {
        if !self.visible || self.live_ink || self.sampling || self.stopped {
            StatusStep::Idle
        } else if self.due_ns > now_ns {
            StatusStep::At(self.due_ns)
        } else {
            self.sampling = true;
            StatusStep::Sample
        }
    }

    fn sampled(&mut self, now_ns: u64, sample: StatusSample) -> Option<SystemStatus> {
        self.sampling = false;
        let Some((status, delay)) = sample else {
            self.stopped = true;
            return None;
        };
        self.due_ns = now_ns.saturating_add(delay.max(Duration::from_millis(1)).as_nanos().min(u128::from(u64::MAX)) as u64);
        (self.last.as_ref() != Some(&status)).then(|| {
            self.last = Some(status.clone());
            status
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_only_while_visible_without_live_ink_and_restarts_when_reopened() {
        let status = || Some((SystemStatus { clock_text: Some("12:34".into()), battery: None }, Duration::from_secs(60)));
        let mut sampler = StatusSchedule::default();
        assert_eq!(sampler.next(0), StatusStep::Idle);
        sampler.set_visible(true);
        assert_eq!(sampler.next(10), StatusStep::Sample);
        assert_eq!(sampler.next(10), StatusStep::Idle);
        assert!(sampler.sampled(20, status()).is_some());
        assert_eq!(sampler.next(30), StatusStep::At(60_000_000_020));
        sampler.set_live_ink(true);
        assert_eq!(sampler.next(40), StatusStep::Idle);
        sampler.set_visible(false);
        sampler.set_visible(true);
        assert_eq!(sampler.next(50), StatusStep::Idle);
        sampler.set_live_ink(false);
        assert_eq!(sampler.next(60), StatusStep::Sample);
        assert!(sampler.sampled(70, status()).is_some());
        assert_eq!(sampler.next(60_000_000_070), StatusStep::Sample);
        assert!(sampler.sampled(60_000_000_080, status()).is_none());
        assert_eq!(sampler.next(120_000_000_080), StatusStep::Sample);
        assert!(sampler.sampled(120_000_000_090, None).is_none());
        assert_eq!(sampler.next(u64::MAX), StatusStep::Idle);
    }
}
