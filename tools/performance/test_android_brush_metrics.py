import unittest
from android_brush_metrics import completion_window, input_completions


class CompletionWindowTests(unittest.TestCase):
    def test_input_completions_exclude_refinement_duplicates_hover_and_drain(self):
        report = {
            "motion": {"begin_ns": 0, "end_ns": 100, "active_intervals_ns": [[10, 40], [60, 90]]},
            "input_fields": ["event_ns", "worker_start_ns", "cpu_input_ns", "phase"],
            "inputs": [[11, 9, 2, 1], [21, 19, 2, 2], [29, 28, 1, 0], [39, 38, 1, 3], [61, 58, 3, 1], [86, 84, 2, 2]],
            "renderer_before": {"frames": 0},
            "completions": [[1, 12, 18, 1, 11], [2, 19, 20, 2, 11], [3, 22, 25, 2, 11],
                            [4, 26, 28, 3, 21], [5, 32, 38, 4, 21], [6, 39, 48, 5, 21],
                            [7, 62, 70, 6, 61], [8, 72, 78, 7, 61], [9, 87, 92, 8, 86]],
        }
        self.assertEqual(input_completions(report), [[report["completions"][0], report["completions"][3]],
                                                     [report["completions"][6]]])

    def test_pauses_exclude_refinement_and_completion_after_each_contact(self):
        report = {
            "motion": {"begin_ns": 0, "end_ns": 100, "active_intervals_ns": [[10, 30], [60, 90]]},
            "display_before": {"submitted_frames": 0, "completed_frames": 0},
            "display_after_input": {"submitted_frames": 6, "completed_frames": 6},
            "renderer_before": {"frames": 0},
            "completions": [[1, 10, 20, 1], [2, 25, 32, 2], [3, 35, 45, 3],
                            [4, 65, 75, 4], [5, 85, 90, 5], [6, 95, 99, 6]],
        }
        result = completion_window(report)
        self.assertEqual(result["submitted"], 4)
        self.assertEqual(result["completed"], 2)
        self.assertEqual(result["pending_at_input_end"], 2)
        self.assertEqual(result["active_input_seconds"], 50 / 1e9)
        self.assertEqual(result["completed_per_s"], 2 / (50 / 1e9))
        self.assertEqual(result["accounting"], "active-input-intervals-nonempty")
        self.assertEqual(result["completion_gaps_ms"], [])

    def test_excludes_boundary_and_empty_updates_and_retains_pending(self):
        report = {
            "motion": {"begin_ns": 100, "end_ns": 200},
            "display_before": {"submitted_frames": 9, "completed_frames": 8},
            "display_after_input": {"submitted_frames": 14, "completed_frames": 13},
            "renderer_before": {"frames": 6},
            "completions": [[9, 90, 110, 6], [10, 100, 130, 7],
                            [11, 140, 160, 7], [12, 150, 190, 8],
                            [13, 180, 200, 9], [14, 200, 220, 10]],
        }
        result = completion_window(report)
        self.assertEqual(result["submitted"], 3)
        self.assertEqual(result["completed"], 2)
        self.assertEqual(result["pending_at_input_end"], 1)
        self.assertEqual(result["empty_updates"], 1)
        self.assertEqual(result["snapshot_pending"], 1)
        self.assertEqual(result["accounting"], "input-window-nonempty")
        self.assertEqual(result["completion_gaps_ms"], [60e-6])


if __name__ == "__main__":
    unittest.main()
