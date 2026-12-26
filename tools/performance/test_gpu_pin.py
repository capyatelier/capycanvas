import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import gpu_pin


def gpus(directory):
    with patch.object(gpu_pin, "LOCK_DIR", Path(directory)):
        return [gpu_pin.Gpu("21:00.0", "A", 5, 100, 1, False), gpu_pin.Gpu("c1:00.0", "A", 0, 100, 2, False),
                gpu_pin.Gpu("f1:00.0", "A", 0, 100, 0, True)]


class Picker(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.gpus = gpus(self.directory.name)
        self.held = []

    def hold(self, bus, kind):
        gpu = next(gpu for gpu in self.gpus if gpu.bus == bus)
        self.held.append(gpu_pin.try_lock(gpu, kind))

    def tearDown(self):
        for descriptor in self.held:
            os.close(descriptor)

    def buses(self, kind):
        return [gpu.bus for gpu in gpu_pin.preference(kind, self.gpus)]

    def test_bus_names_are_normalized(self):
        for text in ("c1:00.0", "c1:00", "0000:C1:00.0", "00000000:C1:00.0"):
            self.assertEqual(gpu_pin.short_bus(text), "c1:00.0")
        with self.assertRaises(SystemExit):
            gpu_pin.short_bus("renderD129")

    def test_neither_benches_nor_tests_use_the_display_gpu_unless_tests_opt_in(self):
        self.assertEqual(self.buses("bench"), ["c1:00.0", "21:00.0"])
        self.assertEqual(self.buses("test"), ["c1:00.0", "21:00.0"])
        with patch.dict(os.environ, {"CAPY_GPU_ALLOW_DISPLAY": "1"}):
            self.assertEqual(self.buses("test"), ["c1:00.0", "21:00.0", "f1:00.0"])
            self.assertEqual(self.buses("bench"), ["c1:00.0", "21:00.0"])

    def test_the_least_busy_gpu_comes_first(self):
        self.hold("c1:00.0", "test")
        self.assertEqual(self.buses("test")[:2], ["21:00.0", "c1:00.0"])

    def test_a_bench_excludes_tests_and_other_benches_on_its_gpu_only(self):
        self.hold("c1:00.0", "bench")
        with patch.object(gpu_pin, "gpus", lambda: self.gpus):
            self.assertEqual(gpu_pin.pick("bench", "auto").bus, "21:00.0")
            self.assertEqual(gpu_pin.pick("test", "auto").bus, "21:00.0")
            self.hold("21:00.0", "bench")
            self.assertNotEqual(gpu_pin.pick("test", "auto").bus, "f1:00.0")
            with patch.dict(os.environ, {"CAPY_GPU_ALLOW_DISPLAY": "1"}):
                self.assertEqual(gpu_pin.pick("test", "auto").bus, "f1:00.0")

    def test_a_waiting_bench_keeps_new_tests_off_its_gpu(self):
        self.hold("c1:00.0", "test")
        queued = gpu_pin.flock_now(self.gpus[1].queue, gpu_pin.fcntl.LOCK_EX)
        self.addCleanup(os.close, queued)
        self.assertIsNone(gpu_pin.try_lock(self.gpus[1], "test"))
        with patch.object(gpu_pin, "gpus", lambda: self.gpus):
            self.assertEqual(gpu_pin.pick("test", "auto").bus, "21:00.0")
        self.hold("21:00.0", "test")
        self.assertIsNotNone(self.held[-1])

    def test_shared_holders_share_a_gpu_and_block_a_bench(self):
        self.hold("c1:00.0", "test")
        self.hold("c1:00.0", "test")
        self.assertEqual(self.gpus[1].holders(), 2)
        self.assertIsNone(gpu_pin.try_lock(self.gpus[1], "bench"))

    def test_a_waiting_claim_enumerates_vulkan_once_and_keeps_its_gpu(self):
        rows = "00000000:C1:00.0, GPU-a, A, 0, 100\n"
        polls = []

        def nvidia_smi(*arguments, **options):
            polls.append(arguments)
            if len(polls) == 4:
                os.close(self.held.pop())
            return gpu_pin.subprocess.CompletedProcess([], 0, stdout=rows)

        gpu_pin.vulkan_uuids.cache_clear()
        self.addCleanup(gpu_pin.vulkan_uuids.cache_clear)
        self.hold("c1:00.0", "bench")
        with patch.object(gpu_pin, "LOCK_DIR", Path(self.directory.name)), \
                patch.object(gpu_pin, "POLL_SECONDS", 0), \
                patch.object(gpu_pin.subprocess, "run", side_effect=nvidia_smi), \
                patch.object(gpu_pin, "enumerate_vulkan", side_effect=[["GPU-a"], [], [], []]) as enumerate_vulkan, \
                patch.object(gpu_pin.Path, "read_text", return_value="0\n"):
            gpu, descriptor = gpu_pin.claim("test", "auto", 5)
        os.close(descriptor)
        self.assertEqual((gpu.bus, gpu.index), ("c1:00.0", 0))
        self.assertEqual(enumerate_vulkan.call_count, 1)

    def test_a_claim_with_only_the_display_gpu_fails_at_once_unless_tests_opt_in(self):
        display = [gpu for gpu in self.gpus if gpu.display]
        with patch.object(gpu_pin, "gpus", return_value=display), patch.dict(os.environ, {}, clear=True):
            with self.assertRaisesRegex(SystemExit, "CAPY_GPU_ALLOW_DISPLAY=1"):
                gpu_pin.claim("test", "auto", None)
            with self.assertRaisesRegex(SystemExit, "No GPU here can take a bench"):
                gpu_pin.claim("bench", "auto", None)
        with patch.object(gpu_pin, "gpus", return_value=display), \
                patch.dict(os.environ, {"CAPY_GPU_ALLOW_DISPLAY": "1"}, clear=True):
            gpu, descriptor = gpu_pin.claim("test", "auto", None)
        os.close(descriptor)
        self.assertEqual(gpu.bus, "f1:00.0")

    def test_a_gpu_that_needs_a_reset_and_is_not_listed_by_vulkan_is_left_out(self):
        rows = "00000000:21:00.0, GPU-a, A, [N/A], 12\n00000000:C1:00.0, GPU-b, A, 0, 13\n"
        listed = gpu_pin.subprocess.CompletedProcess([], 0, stdout=rows)
        with patch.object(gpu_pin, "LOCK_DIR", Path(self.directory.name)), \
                patch.object(gpu_pin.subprocess, "run", return_value=listed), \
                patch.object(gpu_pin, "vulkan_uuids", return_value=["GPU-b"]), \
                patch.object(gpu_pin.Path, "read_text", return_value="0\n"):
            self.assertEqual([(gpu.bus, gpu.index) for gpu in gpu_pin.gpus()], [("c1:00.0", 0)])
            gpu, descriptor = gpu_pin.claim("test", "auto", 5)
        os.close(descriptor)
        self.assertEqual(gpu.bus, "c1:00.0")

    def test_a_test_lists_its_gpu_first_for_programs_that_open_the_default_one(self):
        self.assertEqual(gpu_pin.first_in_vulkan(self.gpus[1]), {"DRI_PRIME": "pci-0000_c1_00_0", "LAYER_GPU_INDEX": "0"})

    def test_a_named_gpu_is_found_by_index_or_address(self):
        self.assertEqual(gpu_pin.named("2", self.gpus).bus, "c1:00.0")
        self.assertEqual(gpu_pin.named("f1:00", self.gpus).index, 0)

    def test_a_lock_already_held_by_the_launching_pick_is_not_taken_again(self):
        self.hold("c1:00.0", "bench")
        with patch.dict(os.environ, {gpu_pin.LOCKED: "c1:00.0"}):
            with gpu_pin.GpuLock(self.gpus[1], "bench", timeout=0):
                pass


if __name__ == "__main__":
    unittest.main()
