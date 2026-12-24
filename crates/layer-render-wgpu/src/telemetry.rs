//! Visible diagnostics encode bounded, nonblocking timestamps with the drawing.
use crate::frame_timing::{GpuFrameSample, GpuFrameTimer};
use layer_render::{RendererTelemetry, TimingSamples};
use std::sync::Mutex;

pub const GPU_PHASES: usize = 19;

const PHASE_NAMES: [&std::ffi::CStr; GPU_PHASES] = [
    c"Capy GPU paint ns", c"Capy GPU prediction ns", c"Capy GPU composition ns",
    c"Capy GPU heal candidates ns", c"Capy GPU heal seed ns", c"Capy GPU heal apply ns",
    c"Capy GPU heal pyramid ns", c"Capy GPU heal relaxation ns",
    c"Capy GPU display sources ns", c"Capy GPU main composition ns", c"Capy GPU overview composition ns",
    c"Capy GPU main mips ns", c"Capy GPU overview mips ns", c"Capy GPU Navigator ns",
    c"Capy GPU native capture ns", c"Capy GPU native encoding ns",
    c"Capy GPU Liquify map ns", c"Capy GPU Liquify originals ns", c"Capy GPU Liquify reconstruct ns",
];

pub fn gpu_phase_name(phase: usize) -> String {
    let name = PHASE_NAMES[phase].to_str().unwrap_or_default();
    name.trim_start_matches("Capy GPU ").trim_end_matches(" ns").to_lowercase().replace(' ', "_")
}

struct Ticket { id: u64, frame: u64, settled: bool }

#[derive(Default)]
struct GpuSamples {
    timer: Option<GpuFrameTimer>,
    frame: u64,
    tickets: u64,
    outstanding: Vec<Ticket>,
    samples: TimingSamples,
    phases: Vec<GpuFrameTimer>,
    elapsed: Vec<(u64, Option<u64>)>,
    #[cfg(any(test, feature = "bench"))]
    profiled: Option<Vec<(u64, usize, u64)>>,
}
impl GpuSamples {
    fn timers(&mut self) -> impl Iterator<Item = &mut GpuFrameTimer> {
        self.timer.iter_mut().chain(&mut self.phases)
    }
    fn collect(&mut self) {
        let mut ready = [GpuFrameSample::default(); 256];
        if let Some(timer) = &self.timer {
            for ticket in &mut self.outstanding { ticket.settled = !timer.pending(ticket.id); }
            let (count, drained) = timer.drain_into(&mut ready);
            for sample in &ready[..count] {
                let frame = self.outstanding.iter().position(|ticket| ticket.id == sample.frame).map(|at| self.outstanding.remove(at).frame);
                if sample.status == 1 {
                    if let Some(frame) = frame {
                        crate::performance_trace::counter(c"Capy GPU observation", frame);
                        crate::performance_trace::counter(c"Capy GPU elapsed ns", sample.elapsed_ns);
                    }
                    self.samples.push(sample.elapsed_ns as f32 / 1_000_000.);
                }
                self.elapsed.push((sample.frame, (sample.status == 1).then_some(sample.elapsed_ns)));
            }
            if drained { self.elapsed.extend(self.outstanding.extract_if(.., |ticket| ticket.settled).map(|ticket| (ticket.id, None))); }
        }
        for (index, timer) in self.phases.iter().enumerate() {
            let count = timer.take_into(&mut ready);
            for sample in &ready[..count] {
                if sample.status == 1 {
                    crate::performance_trace::counter(c"Capy GPU phase observation", sample.frame);
                    crate::performance_trace::counter(PHASE_NAMES[index], sample.elapsed_ns);
                    #[cfg(any(test, feature = "bench"))]
                    if let Some(profiled) = &mut self.profiled {
                        profiled.push((sample.frame, index, sample.elapsed_ns));
                    }
                }
            }
        }
    }
}

pub(super) struct Telemetry {
    pub enabled: bool,
    pub timed: bool,
    pub cpu: TimingSamples,
    gpu: Mutex<GpuSamples>,
    pub supported: bool,
    pub phase_timestamps: bool,
    #[cfg(any(test, feature = "bench"))]
    profile: Option<bool>,
}
impl Telemetry {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let supported = device.features().contains(wgpu::Features::TIMESTAMP_QUERY) && queue.get_timestamp_period() > 0.;
        Self {
            enabled: false,
            timed: false,
            cpu: TimingSamples::default(),
            gpu: Mutex::default(),
            supported,
            phase_timestamps: supported && device.features().contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            #[cfg(any(test, feature = "bench"))]
            profile: None,
        }
    }
    fn traced(&self) -> bool {
        #[cfg(any(test, feature = "bench"))]
        if let Some(profile) = self.profile {
            return profile;
        }
        crate::performance_trace::enabled()
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn set_profile(&mut self, profile: Option<bool>) {
        self.profile = profile;
        let gpu = self.gpu.get_mut().unwrap();
        if profile != Some(true) {
            gpu.profiled = None;
        } else if gpu.profiled.is_none() {
            gpu.profiled = Some(Vec::new());
        }
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn take_profiled_phases(&mut self) -> Vec<(u64, usize, u64)> {
        let gpu = self.gpu.get_mut().unwrap();
        gpu.collect();
        gpu.profiled.as_mut().map(std::mem::take).unwrap_or_default()
    }
    // Mark the drawing itself without separate start/end queue submissions.
    pub fn begin(
        &mut self,
        device: &crate::PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: u64,
    ) -> Option<u64> {
        let timing = (self.enabled || self.timed || self.traced()) && self.supported;
        let gpu = self.gpu.get_mut().unwrap();
        for timer in gpu.timers() {
            timer.resolve_completed(encoder);
        }
        gpu.collect();
        if !timing {
            return None;
        }
        gpu.frame = frame;
        gpu.tickets += 1;
        let ticket = gpu.tickets;
        let timer = gpu
            .timer
            .get_or_insert_with(|| GpuFrameTimer::with_device(device, queue));
        timer.begin_encoded(encoder, ticket).then(|| { gpu.outstanding.push(Ticket { id: ticket, frame, settled: false }); ticket })
    }
    pub fn take_elapsed(&mut self) -> Vec<(u64, Option<u64>)> {
        let gpu = self.gpu.get_mut().unwrap();
        gpu.collect();
        std::mem::take(&mut gpu.elapsed)
    }
    pub fn end(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.gpu.get_mut().unwrap().timer {
            timer.end_encoded(encoder);
        }
    }
    pub fn submitted(&mut self, queue: &wgpu::Queue) {
        if let Some(timer) = &mut self.gpu.get_mut().unwrap().timer {
            timer.submitted(queue);
        }
        for timer in &mut self.gpu.get_mut().unwrap().phases {
            timer.submitted(queue);
        }
    }
    // Diagnostic-only GPU intervals. They include inter-submission scheduling
    // gaps, not hardware occupancy. Slots drop observations instead of waiting.
    pub fn phase_begin(
        &mut self,
        index: usize,
        device: &crate::PipelineDevice,
        queue: &wgpu::Queue,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> bool {
        if !self.phase_timestamps || !self.traced() {
            return false;
        }
        let gpu = self.gpu.get_mut().unwrap();
        if gpu.phases.is_empty() {
            gpu.phases = PHASE_NAMES.map(|_| GpuFrameTimer::with_device(device, queue)).into();
        }
        let frame = gpu.frame;
        gpu.phases[index].begin_encoded_submission(encoder, frame)
    }
    pub fn phase_end(&mut self, index: usize, encoder: &mut crate::submission::CommandEncoder) {
        if let Some(timer) = self.gpu.get_mut().unwrap().phases.get_mut(index)
            && timer.is_active()
        {
            timer.end_encoded(encoder.diagnostics());
        }
    }
    pub fn snapshot(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> RendererTelemetry {
        let samples = self
            .gpu
            .try_lock()
            .map(|mut gpu| {
                for timer in gpu.timers() {
                    timer.poll(device, queue);
                }
                gpu.collect();
                gpu.samples.clone()
            })
            .unwrap_or_default();
        RendererTelemetry {
            cpu: self.cpu.clone(),
            gpu: samples,
            gpu_timestamps: self.supported,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Telemetry {
        pub(crate) fn prepare(&mut self, device: &crate::PipelineDevice, queue: &wgpu::Queue) {
            let timer = self.gpu.get_mut().unwrap().timer.get_or_insert_with(|| GpuFrameTimer::with_device(device, queue));
            pollster::block_on(timer.prepare()).unwrap();
        }
        pub(crate) fn completed_snapshot(&self, device: &crate::PipelineDevice, queue: &wgpu::Queue) -> RendererTelemetry {
            for _ in 0..2 {
                crate::test_support::complete_device(device);
                self.snapshot(device, queue);
            }
            self.snapshot(device, queue)
        }
    }

    #[test]
    fn completed_timers_resolve_inside_the_next_drawing_submission() {
        let instance = crate::WgpuRasterizer::headless_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("Hardware adapter required");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        })).unwrap();
        let device=crate::PipelineDevice::from(device);device.bind_queue(&queue);
        #[cfg(not(target_arch="wasm32"))]
        device.initialize_poll_owner().unwrap();
        let wait=||crate::test_support::complete_device(&device);
        let mut telemetry = Telemetry::new(&device, &queue);
        telemetry.enabled = true;
        let gpu=telemetry.gpu.get_mut().unwrap();
        gpu.timer=Some(GpuFrameTimer::with_device(&device,&queue));
        gpu.phases=(0..2).map(|_|GpuFrameTimer::with_device(&device,&queue)).collect();
        for timer in gpu.timer.iter().chain(&gpu.phases) {pollster::block_on(timer.prepare()).unwrap();}
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {label: None, size: 4096, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false});
        let mut drawing = device.create_command_encoder(&Default::default());
        telemetry.begin(&device, &queue, &mut drawing, 1);
        for timer in &mut telemetry.gpu.get_mut().unwrap().phases {
            assert!(timer.begin_encoded(&mut drawing, 1));
            drawing.clear_buffer(&buffer, 0, None);
            timer.end_encoded(&mut drawing);
        }
        telemetry.end(&mut drawing);
        queue.submit([drawing.finish()]);
        telemetry.submitted(&queue);
        wait();
        let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
        let completed=|gpu:&GpuSamples|gpu.timer.iter().chain(&gpu.phases).map(GpuFrameTimer::completed).sum::<usize>();
        while completed(telemetry.gpu.get_mut().unwrap())<3 {assert!(std::time::Instant::now()<deadline,"the first drawing completes");wait();}
        let ready=|gpu:&GpuSamples|gpu.timer.iter().chain(&gpu.phases).map(|timer|timer.take_into(&mut [GpuFrameSample::default();4])).sum::<usize>();
        let mut drawing = device.create_command_encoder(&Default::default());
        telemetry.begin(&device, &queue, &mut drawing, 2);
        wait();wait();
        assert_eq!(ready(telemetry.gpu.get_mut().unwrap()),0,"completed timers resolve in the next drawing, not in submissions of their own");
        telemetry.end(&mut drawing);
        queue.submit([drawing.finish()]);
        telemetry.submitted(&queue);
        let mut delivered=0;
        while delivered<3 {assert!(std::time::Instant::now()<deadline,"the drawing submission resolves the frame timer and both phases");wait();delivered+=ready(telemetry.gpu.get_mut().unwrap());}
        assert_eq!(delivered,3);
    }

    fn timed_telemetry() -> (crate::PipelineDevice, wgpu::Queue, Telemetry) {
        telemetry_with(wgpu::Features::TIMESTAMP_QUERY)
    }

    fn telemetry_with(features: wgpu::Features) -> (crate::PipelineDevice, wgpu::Queue, Telemetry) {
        let instance = crate::WgpuRasterizer::headless_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("Hardware adapter required");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & features,
            ..Default::default()
        })).unwrap();
        let device = crate::PipelineDevice::from(device);
        device.bind_queue(&queue);
        #[cfg(not(target_arch = "wasm32"))]
        device.initialize_poll_owner().unwrap();
        let mut telemetry = Telemetry::new(&device, &queue);
        telemetry.enabled = true;
        let gpu = telemetry.gpu.get_mut().unwrap();
        gpu.timer = Some(GpuFrameTimer::with_device(&device, &queue));
        pollster::block_on(gpu.timer.as_ref().unwrap().prepare()).unwrap();
        (device, queue, telemetry)
    }

    fn submit(device: &crate::PipelineDevice, queue: &wgpu::Queue, telemetry: &mut Telemetry) -> Option<u64> {
        let mut encoder = device.create_command_encoder(&Default::default());
        let ticket = telemetry.begin(device, queue, &mut encoder, 7);
        telemetry.end(&mut encoder);
        queue.submit([encoder.finish()]);
        telemetry.submitted(queue);
        ticket
    }

    fn delivered(device: &crate::PipelineDevice, queue: &wgpu::Queue, telemetry: &mut Telemetry, tickets: &[u64]) -> std::collections::BTreeMap<u64, Option<u64>> {
        let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
        let mut delivered = std::collections::BTreeMap::new();
        while delivered.len() < tickets.len() {
            assert!(std::time::Instant::now() < deadline, "every ticket is delivered or cancelled: {delivered:?} of {tickets:?}");
            crate::test_support::complete_device(device);
            submit(device, queue, telemetry);
            for (ticket, elapsed) in telemetry.take_elapsed().into_iter().filter(|(ticket, _)| tickets.contains(ticket)) {
                assert!(delivered.insert(ticket, elapsed).is_none(), "ticket {ticket} comes back once");
            }
        }
        delivered
    }

    #[test]
    fn a_profile_keeps_phase_samples_under_their_submission_and_no_profile_times_no_phase() {
        let (device, queue, mut telemetry) = telemetry_with(wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        if !telemetry.phase_timestamps {
            return;
        }
        telemetry.enabled = false;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4096, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let frame = |telemetry: &mut Telemetry, submission: u64| {
            let mut encoder = crate::submission::CommandEncoder::new(&device, &Default::default());
            telemetry.begin(&device, &queue, encoder.diagnostics(), submission);
            let timed = telemetry.phase_begin(0, &device, &queue, &mut encoder);
            encoder.diagnostics().clear_buffer(&buffer, 0, None);
            telemetry.phase_end(0, &mut encoder);
            telemetry.end(encoder.diagnostics());
            encoder.submit(&queue);
            telemetry.submitted(&queue);
            timed
        };
        telemetry.set_profile(Some(false));
        assert!(!frame(&mut telemetry, 1), "a sweep without a profile times no phase, whatever tracing says");
        assert!(telemetry.gpu.get_mut().unwrap().phases.is_empty());
        assert!(telemetry.take_profiled_phases().is_empty());
        telemetry.set_profile(Some(true));
        let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
        let (mut timed, mut kept) = (Vec::new(), Vec::new());
        for submission in 2.. {
            assert!(std::time::Instant::now() < deadline, "a profiled phase comes back: timed {timed:?}");
            if frame(&mut telemetry, submission) { timed.push(submission); }
            crate::test_support::complete_device(&device);
            kept.extend(telemetry.take_profiled_phases());
            if !kept.is_empty() { break; }
        }
        assert!(kept.iter().all(|&(submission, phase, _)| phase == 0 && timed.contains(&submission)), "{kept:?} of {timed:?}");
        telemetry.set_profile(Some(false));
        assert!(telemetry.take_profiled_phases().is_empty(), "turning the profile off drops what it kept");
    }

    #[test]
    fn every_timed_submission_takes_its_own_ticket_whatever_frame_it_reports() {
        let (device, queue, mut telemetry) = timed_telemetry();
        let tickets: Vec<_> = (0..2).map(|_| submit(&device, &queue, &mut telemetry).unwrap()).collect();
        assert_ne!(tickets[0], tickets[1], "a settle submission that reports its drawing's frame takes a ticket of its own");
        let delivered = delivered(&device, &queue, &mut telemetry, &tickets);
        assert!(delivered.values().all(Option::is_some), "each sample comes back under its own ticket: {delivered:?}");
    }

    #[test]
    fn every_ticket_is_delivered_or_cancelled_after_timing_stops() {
        let (device, queue, mut telemetry) = timed_telemetry();
        let mut dropped = device.create_command_encoder(&Default::default());
        let lost = telemetry.begin(&device, &queue, &mut dropped, 7).unwrap();
        drop(dropped);
        let timed = submit(&device, &queue, &mut telemetry).unwrap();
        telemetry.enabled = false;
        let delivered = delivered(&device, &queue, &mut telemetry, &[lost, timed]);
        assert_eq!(delivered[&lost], None, "a ticket whose encoder was dropped is cancelled");
        assert!(delivered[&timed].is_some(), "a submitted ticket is still delivered once timing stops");
    }

    #[test]
    fn sustained_diagnostics_retire_frame_and_phase_samples_without_panel_queries() {
        let instance = crate::WgpuRasterizer::headless_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("Hardware adapter required");
        assert_ne!(adapter.get_info().device_type, wgpu::DeviceType::Cpu);
        assert!(adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY));
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        })).unwrap();
        let device=crate::PipelineDevice::from(device);device.bind_queue(&queue);
        #[cfg(not(target_arch="wasm32"))]
        device.initialize_poll_owner().unwrap();
        let mut telemetry = Telemetry::new(&device, &queue);
        telemetry.enabled = true;
        let gpu=telemetry.gpu.get_mut().unwrap();
        gpu.timer=Some(GpuFrameTimer::with_device(&device,&queue));
        gpu.phases=(0..2).map(|_|GpuFrameTimer::with_device(&device,&queue)).collect();
        for timer in gpu.timer.iter().chain(&gpu.phases) {pollster::block_on(timer.prepare()).unwrap();}
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4096,
            usage: wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for frame in 1..=300 {
            let mut encoder = device.create_command_encoder(&Default::default());
            telemetry.begin(&device, &queue, &mut encoder, frame);
            for timer in &mut telemetry.gpu.get_mut().unwrap().phases {
                assert!(timer.begin_encoded(&mut encoder, frame));
                encoder.clear_buffer(&buffer, 0, None);
                timer.end_encoded(&mut encoder);
            }
            telemetry.end(&mut encoder);
            queue.submit([encoder.finish()]);
            telemetry.submitted(&queue);
            crate::test_support::complete_device(&device);
            let gpu = telemetry.gpu.get_mut().unwrap();
            gpu.timer.as_mut().unwrap().poll(&device, &queue);
            for timer in &mut gpu.phases { timer.poll(&device, &queue); }
            crate::test_support::complete_device(&device);
        }
        let samples = telemetry.completed_snapshot(&device, &queue);
        assert_eq!(samples.gpu.count, 300);
        assert_eq!(samples.gpu.ordered().len(), 120);
        let gpu = telemetry.gpu.get_mut().unwrap();
        for timer in std::iter::once(gpu.timer.as_ref().unwrap()).chain(gpu.phases.iter()) {
            let stats = timer.stats();
            assert_eq!(stats.requested, 300);
            assert_eq!(stats.skipped, 0);
            assert_eq!(stats.invalid, 0);
            assert_eq!(stats.pending, 0);
            assert_eq!(timer.take_into(&mut [GpuFrameSample::default(); 1]), 0);
        }
    }

    #[test]
    fn a_device_that_times_only_whole_passes_profiles_no_phase() {
        let (device, queue, mut telemetry) = timed_telemetry();
        telemetry.set_profile(Some(true));
        let mut encoder = crate::submission::CommandEncoder::new(&device, &Default::default());
        assert!(!telemetry.phase_begin(0, &device, &queue, &mut encoder));
        assert!(telemetry.gpu.get_mut().unwrap().phases.is_empty(), "profiling allocates no phase query sets");
    }

    #[test]
    fn disabled_phase_markers_keep_shared_compute_pass_open() {
        let (device, queue, mut telemetry) = timed_telemetry();
        let mut encoder = crate::submission::CommandEncoder::new(&device, &Default::default());
        assert!(!telemetry.phase_begin(8, &device, &queue, &mut encoder));
        telemetry.phase_end(8, &mut encoder);
        assert!(!encoder.has_work());
        assert_eq!(encoder.pass_count(), 0);

        let _ = encoder.compute_pass();
        assert_eq!(encoder.pass_count(), 1);
        assert!(!telemetry.phase_begin(9, &device, &queue, &mut encoder));
        let _ = encoder.compute_pass();
        telemetry.phase_end(9, &mut encoder);
        let _ = encoder.compute_pass();
        assert_eq!(encoder.pass_count(), 1);
    }
}
