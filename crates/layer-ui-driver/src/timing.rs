use ctk_runtime::state::{PopupFrameSample, WindowFrameSample};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StageFrameTiming {
    pub presented_ns: u64,
    pub newest_input_ns: u64,
    pub input_to_present_ns: Option<u64>,
    pub ui_build_ns: u64,
    pub frame_start_ns: u64,
    pub frame_end_ns: u64,
    pub compositor_total_ns: u64,
    pub cpu_prepare_ns: u64,
    pub cpu_encode_ns: u64,
    pub cpu_submit_ns: u64,
    pub gpu_pass_ns: Option<u64>,
    pub logical_size: [u32; 2],
    pub alloc_count: u64,
    pub swapchain_reconfigured: bool,
    pub thread_cpu_ms: f64,
}

impl From<&WindowFrameSample> for StageFrameTiming {
    fn from(sample: &WindowFrameSample) -> Self {
        let input_to_present_ns = (sample.newest_input_ns > 0)
            .then(|| sample.presented_ns.checked_sub(sample.newest_input_ns))
            .flatten();
        Self {
            presented_ns: sample.presented_ns,
            newest_input_ns: sample.newest_input_ns,
            input_to_present_ns,
            ui_build_ns: sample.ui_build_ns,
            frame_start_ns: sample.frame_start_ns,
            frame_end_ns: sample.frame_end_ns,
            compositor_total_ns: sample.frame_end_ns.saturating_sub(sample.frame_start_ns),
            cpu_prepare_ns: sample.cpu_prepare_ns,
            cpu_encode_ns: sample.cpu_encode_ns,
            cpu_submit_ns: sample.cpu_submit_ns,
            gpu_pass_ns: sample.gpu_pass_ns,
            logical_size: sample.logical_size,
            alloc_count: sample.alloc_count,
            swapchain_reconfigured: sample.swapchain_reconfigured,
            thread_cpu_ms: sample.thread_cpu_ms,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StageTimingSummary {
    pub frame_count: usize,
    pub tagged_input_frames: usize,
    pub ui_build_frames: usize,
    pub gpu_timestamp_frames: usize,
    pub moving_hz: f64,
    pub gap_p99_ms: f64,
    pub gap_max_ms: f64,
    pub input_to_present_p50_ms: Option<f64>,
    pub input_to_present_p99_ms: Option<f64>,
    pub ui_build_p50_ms: f64,
    pub ui_build_p95_ms: f64,
    pub cpu_prepare_p50_ms: f64,
    pub cpu_prepare_p95_ms: f64,
    pub cpu_encode_p50_ms: f64,
    pub cpu_encode_p95_ms: f64,
    pub cpu_submit_p50_ms: f64,
    pub cpu_submit_p95_ms: f64,
    pub compositor_total_p50_ms: f64,
    pub compositor_total_p95_ms: f64,
    pub gpu_pass_p50_ms: Option<f64>,
    pub gpu_pass_p95_ms: Option<f64>,
    pub thread_cpu_p50_ms: f64,
    pub thread_cpu_p95_ms: f64,
    pub swapchain_reconfigures: u64,
    pub total_buffer_allocs: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FrameInspection {
    pub window_frames: Vec<StageFrameTiming>,
    pub summary: StageTimingSummary,
    pub popup_frames: Vec<PopupFrameSample>,
    pub canvas_presented: Vec<[u64; 4]>,
    pub action_to_snapshot_ns: Vec<u64>,
    pub ui_presents: u64,
    pub swapchain_reconfigures: u64,
}

pub fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let idx = (((sorted.len() - 1) as f64) * p.clamp(0.0, 1.0)).round() as usize;
    sorted[idx]
}

pub fn optional_percentile(values: &[f64], p: f64) -> Option<f64> {
    (!values.is_empty()).then(|| percentile(values, p))
}

fn ns_to_ms(ns: u64) -> f64 {
    ns as f64 / 1_000_000.0
}

pub fn summarize_window_frames(frames: &[WindowFrameSample]) -> StageTimingSummary {
    if frames.is_empty() {
        return StageTimingSummary::default();
    }
    let tagged_input_frames = frames.iter().filter(|f| f.newest_input_ns > 0).count();
    let ui_builds_ms: Vec<f64> = frames
        .iter()
        .filter(|f| f.ui_build_ns > 0)
        .map(|f| ns_to_ms(f.ui_build_ns))
        .collect();
    let gpu_ms: Vec<f64> = frames
        .iter()
        .filter_map(|f| f.gpu_pass_ns.map(ns_to_ms))
        .collect();
    let input_lat_ms: Vec<f64> = frames
        .iter()
        .filter(|f| f.newest_input_ns > 0 && f.presented_ns >= f.newest_input_ns)
        .map(|f| ns_to_ms(f.presented_ns.saturating_sub(f.newest_input_ns)))
        .collect();
    let prepare_ms: Vec<f64> = frames.iter().map(|f| ns_to_ms(f.cpu_prepare_ns)).collect();
    let encode_ms: Vec<f64> = frames.iter().map(|f| ns_to_ms(f.cpu_encode_ns)).collect();
    let submit_ms: Vec<f64> = frames.iter().map(|f| ns_to_ms(f.cpu_submit_ns)).collect();
    let total_ms: Vec<f64> = frames
        .iter()
        .map(|f| ns_to_ms(f.frame_end_ns.saturating_sub(f.frame_start_ns)))
        .collect();
    let thread_cpu_ms: Vec<f64> = frames.iter().map(|f| f.thread_cpu_ms).collect();

    let (moving_hz, gap_p99_ms, gap_max_ms) = if frames.len() >= 2 {
        let span_s = frames
            .last()
            .unwrap()
            .presented_ns
            .saturating_sub(frames[0].presented_ns) as f64
            / 1e9;
        let hz = if span_s > 0.0 {
            (frames.len() - 1) as f64 / span_s
        } else {
            0.0
        };
        let gaps: Vec<f64> = frames
            .windows(2)
            .map(|w| ns_to_ms(w[1].presented_ns.saturating_sub(w[0].presented_ns)))
            .collect();
        let max_gap = gaps.iter().copied().reduce(f64::max).unwrap_or(0.0);
        (hz, percentile(&gaps, 0.99), max_gap)
    } else {
        (0.0, 0.0, 0.0)
    };

    StageTimingSummary {
        frame_count: frames.len(),
        tagged_input_frames,
        ui_build_frames: ui_builds_ms.len(),
        gpu_timestamp_frames: gpu_ms.len(),
        moving_hz,
        gap_p99_ms,
        gap_max_ms,
        input_to_present_p50_ms: optional_percentile(&input_lat_ms, 0.50),
        input_to_present_p99_ms: optional_percentile(&input_lat_ms, 0.99),
        ui_build_p50_ms: percentile(&ui_builds_ms, 0.50),
        ui_build_p95_ms: percentile(&ui_builds_ms, 0.95),
        cpu_prepare_p50_ms: percentile(&prepare_ms, 0.50),
        cpu_prepare_p95_ms: percentile(&prepare_ms, 0.95),
        cpu_encode_p50_ms: percentile(&encode_ms, 0.50),
        cpu_encode_p95_ms: percentile(&encode_ms, 0.95),
        cpu_submit_p50_ms: percentile(&submit_ms, 0.50),
        cpu_submit_p95_ms: percentile(&submit_ms, 0.95),
        compositor_total_p50_ms: percentile(&total_ms, 0.50),
        compositor_total_p95_ms: percentile(&total_ms, 0.95),
        gpu_pass_p50_ms: optional_percentile(&gpu_ms, 0.50),
        gpu_pass_p95_ms: optional_percentile(&gpu_ms, 0.95),
        thread_cpu_p50_ms: percentile(&thread_cpu_ms, 0.50),
        thread_cpu_p95_ms: percentile(&thread_cpu_ms, 0.95),
        swapchain_reconfigures: frames.iter().filter(|f| f.swapchain_reconfigured).count() as u64,
        total_buffer_allocs: frames.iter().map(|f| f.alloc_count).sum(),
    }
}

pub fn summarize_window_range(
    frames: &[WindowFrameSample],
    begin_ns: u64,
    end_ns: u64,
) -> StageTimingSummary {
    let subset: Vec<WindowFrameSample> = frames
        .iter()
        .filter(|f| f.presented_ns >= begin_ns && f.presented_ns <= end_ns)
        .cloned()
        .collect();
    summarize_window_frames(&subset)
}

pub fn encode_window_frames(frames: &[WindowFrameSample]) -> Vec<Value> {
    frames
        .iter()
        .map(|f| {
            if f.newest_input_ns > 0 {
                json!([f.presented_ns, f.newest_input_ns])
            } else {
                json!(f.presented_ns)
            }
        })
        .collect()
}

pub fn encode_stage_frames(frames: &[WindowFrameSample]) -> Vec<StageFrameTiming> {
    frames.iter().map(StageFrameTiming::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_summary_records_all_pipeline_stages_and_gpu_timestamps() {
        let frames = vec![
            WindowFrameSample {
                presented_ns: 10_008_000_000,
                newest_input_ns: 10_002_000_000,
                ui_build_ns: 450_000,
                frame_start_ns: 10_004_000_000,
                frame_end_ns: 10_005_500_000,
                logical_size: [1600, 1000],
                cpu_prepare_ns: 300_000,
                cpu_encode_ns: 200_000,
                cpu_submit_ns: 100_000,
                gpu_pass_ns: Some(800_000),
                alloc_count: 2,
                swapchain_reconfigured: true,
                thread_cpu_ms: 0.7,
                presented_feedback: true,
                menu_visual: None,
            },
            WindowFrameSample {
                presented_ns: 10_016_000_000,
                newest_input_ns: 10_010_000_000,
                ui_build_ns: 0,
                frame_start_ns: 10_012_000_000,
                frame_end_ns: 10_013_000_000,
                logical_size: [1600, 1000],
                cpu_prepare_ns: 150_000,
                cpu_encode_ns: 100_000,
                cpu_submit_ns: 50_000,
                gpu_pass_ns: Some(400_000),
                alloc_count: 0,
                swapchain_reconfigured: false,
                thread_cpu_ms: 0.3,
                presented_feedback: true,
                menu_visual: None,
            },
            WindowFrameSample {
                presented_ns: 10_024_000_000,
                newest_input_ns: 0,
                ui_build_ns: 250_000,
                frame_start_ns: 10_020_000_000,
                frame_end_ns: 10_021_200_000,
                logical_size: [1600, 1000],
                cpu_prepare_ns: 200_000,
                cpu_encode_ns: 150_000,
                cpu_submit_ns: 80_000,
                gpu_pass_ns: None,
                alloc_count: 1,
                swapchain_reconfigured: false,
                thread_cpu_ms: 0.5,
                presented_feedback: true,
                menu_visual: None,
            },
        ];

        let summary = summarize_window_frames(&frames);
        assert_eq!(summary.frame_count, 3);
        assert_eq!(summary.tagged_input_frames, 2);
        assert_eq!(summary.ui_build_frames, 2);
        assert_eq!(summary.gpu_timestamp_frames, 2);
        assert!((summary.moving_hz - 125.0).abs() < 0.1);
        assert!((summary.gap_p99_ms - 8.0).abs() < 0.01);
        assert!((summary.input_to_present_p50_ms.unwrap() - 6.0).abs() < 0.01);
        assert!((summary.ui_build_p50_ms - 0.45).abs() < 0.21);
        assert!((summary.cpu_prepare_p50_ms - 0.20).abs() < 0.01);
        assert!((summary.cpu_encode_p50_ms - 0.15).abs() < 0.01);
        assert!((summary.cpu_submit_p50_ms - 0.08).abs() < 0.01);
        assert!((summary.gpu_pass_p50_ms.unwrap() - 0.80).abs() < 0.41);
        assert_eq!(summary.swapchain_reconfigures, 1);
        assert_eq!(summary.total_buffer_allocs, 3);

        let stage_frames = encode_stage_frames(&frames);
        assert_eq!(stage_frames[0].input_to_present_ns, Some(6_000_000));
        assert_eq!(stage_frames[0].ui_build_ns, 450_000);
        assert_eq!(stage_frames[0].compositor_total_ns, 1_500_000);
        assert_eq!(stage_frames[2].input_to_present_ns, None);
    }
}
