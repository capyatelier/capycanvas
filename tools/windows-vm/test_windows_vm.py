from contextlib import contextmanager, nullcontext
import base64
import importlib.util
import fcntl
import io
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch


spec = importlib.util.spec_from_file_location("windows_vm", Path(__file__).with_name("windows-vm.py"))
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)


class SyncTests(unittest.TestCase):
    def test_sync_excludes_untracked_target_links_and_preserves_source(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source, destination, state = (root / name for name in ("source", "destination", "state"))
            for path in (source, destination, state):
                path.mkdir()
            subprocess.run(["git", "init", "--quiet", str(source)], check=True)
            (source / ".gitignore").write_text("target/\n")
            (source / "tracked.rs").write_text("tracked source")
            tracked_target = source / "vendor/tracked/target/keep.rs"
            tracked_target.parent.mkdir(parents=True)
            tracked_target.write_text("tracked target source")
            subprocess.run(["git", "add", "-f", ".gitignore", "tracked.rs", "vendor/tracked/target/keep.rs"],
                           cwd=source, check=True)
            untracked = source / "vendor/source/new.rs"
            untracked.parent.mkdir(parents=True)
            untracked.write_text("untracked source")
            (source / "vendor/source-link").symlink_to("source/new.rs")
            generated = root / "generated"
            generated.mkdir()
            (generated / "output").write_text("generated build output")
            targets = [f"vendor/{name}/target" for name in ("heif-oxide", "rust_h265")]
            for name in targets:
                link = source / name
                link.parent.mkdir(parents=True)
                link.symlink_to(generated, target_is_directory=True)
            machine = SimpleNamespace(directory=state)
            with patch.object(vm, "ROOT", source), patch.object(vm, "require_running"), \
                    patch.object(vm, "ssh_command", return_value=["tar", "--extract", "--file=-", "--directory", str(destination)]):
                hashes = vm.sync_machine(machine)
            self.assertEqual(set(hashes), {".gitignore", "tracked.rs", "vendor/tracked/target/keep.rs",
                                          "vendor/source/new.rs", "vendor/source-link"})
            for name in targets:
                self.assertFalse(os.path.lexists(destination / name))
            self.assertEqual((destination / "tracked.rs").read_text(), "tracked source")
            self.assertEqual((destination / "vendor/tracked/target/keep.rs").read_text(), "tracked target source")
            self.assertEqual((destination / "vendor/source/new.rs").read_text(), "untracked source")
            self.assertTrue((destination / "vendor/source-link").is_symlink())
            self.assertEqual(os.readlink(destination / "vendor/source-link"), "source/new.rs")
            self.assertEqual(json.loads((state / "synced.json").read_text()), hashes)


class CredentialTests(unittest.TestCase):
    def test_setup_restricts_existing_state_directory(self):
        with TemporaryDirectory() as directory:
            state = Path(directory)
            iso = state / "windows.iso"
            iso.touch()
            state.chmod(0o755)
            with patch.multiple(vm, STATE=state, ISO_RECORD=state / "iso"), \
                    patch.object(vm, "install_packages"), patch.object(vm, "ensure_kvm_access"), \
                    patch.object(vm.shutil, "which", return_value=None), patch("builtins.print"):
                vm.setup(SimpleNamespace(iso=iso))
            self.assertEqual(state.stat().st_mode & 0o777, 0o700)

    def test_installer_credentials_are_private_with_permissive_umask(self):
        for existing in (False, True):
            with self.subTest(existing=existing), TemporaryDirectory() as directory:
                state = Path(directory)
                paths = {"STATE": state, "BASE": state / "base", "INSTALL": state / "install",
                         "ISO_RECORD": state / "iso", "FIRMWARE": state / "firmware.json",
                         "KEY": state / "id_ed25519", "PASSWORD": state / "password"}
                iso = state / "windows.iso"
                iso.touch()
                paths["ISO_RECORD"].write_text(str(iso))
                paths["KEY"].touch()
                paths["KEY"].with_suffix(".pub").write_text("test-public-key")
                variables = state / "vars"
                variables.touch()
                state.chmod(0o755)
                if existing:
                    paths["PASSWORD"].write_text("old" * 40)
                    paths["PASSWORD"].chmod(0o666)
                previous_umask = os.umask(0)
                try:
                    with patch.multiple(vm, **paths), patch.object(vm, "running", return_value=False), \
                            patch.object(vm, "firmware", return_value={"vars": str(variables)}), \
                            patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)), \
                            patch.object(vm, "launch", side_effect=InterruptedError), \
                            self.assertRaises(InterruptedError):
                        vm.create(SimpleNamespace(gui=False))
                finally:
                    os.umask(previous_umask)
                answer = paths["INSTALL"] / "seed/autounattend.xml"
                self.assertEqual(state.stat().st_mode & 0o777, 0o700)
                for path in (paths["PASSWORD"], answer):
                    self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                value = paths["PASSWORD"].read_text().strip()
                self.assertEqual(len(value), 24)
                self.assertIn(f"<Value>{value}</Value>", answer.read_text())
                self.assertNotIn("@PASSWORD@", answer.read_text())
                self.assertEqual((answer.parent / "password-policy.ps1").read_text(),
                                 (vm.GUEST_FILES / "password-policy.ps1").read_text())

    def test_private_write_rejects_symlinks(self):
        with TemporaryDirectory() as directory:
            target = Path(directory) / "unrelated"
            target.write_text("preserved")
            link = Path(directory) / "credential"
            link.symlink_to(target)
            with self.assertRaises(OSError):
                vm.write_private(link, "replacement")
            self.assertEqual(target.read_text(), "preserved")


class CheckTests(unittest.TestCase):
    def run_check(self, options=(), progress=None, status_error=None, fetch_error=None, cleanup_error=None):
        if progress is None:
            progress = [{"state": "Ready", "task_result": 0, "started": True, "result": {"exit_code": 0}}]
        progress = list(progress)
        clock = [0.0]
        stdout, stderr = [io.TextIOWrapper(io.BytesIO(), encoding="utf-8") for _ in range(2)]
        self.addCleanup(stdout.close)
        self.addCleanup(stderr.close)
        output_bytes = "native input passed\n日本語\n".encode()
        error_bytes = b"\x1b[31mcomplete native stderr\x1b[0m\n"
        polls, events = [], []
        held = [False]

        @contextmanager
        def claim(machine):
            held[0] = True
            try:
                yield
            finally:
                held[0] = False

        def guest(machine, command, **kwargs):
            if "Get-ScheduledTaskInfo" in command and "Unregister-ScheduledTask" not in command:
                polls.append(command)
                if status_error:
                    raise status_error
                if not progress:
                    raise AssertionError("The check did not terminate at its recorded task boundary")
                return subprocess.CompletedProcess([], 0, stdout=json.dumps(progress.pop(0)))
            self.assertIn("Unregister-ScheduledTask", command, "SSH must not directly execute the UI-consuming suite")
            self.assertIn("capycanvas-check-owned-run", command)
            self.assertIn("$task.State -notin 'Running','Queued'", command)
            self.assertIn("$info.LastTaskResult -notin 267009,267011", command)
            self.assertNotIn("Stop-ScheduledTask", command)
            self.assertNotIn(vm.DESKTOP_TASK, command)
            self.assertEqual(events, ["retrieve"])
            events.append("cleanup")
            if cleanup_error:
                raise cleanup_error
            return subprocess.CompletedProcess([], 0)

        with TemporaryDirectory() as directory:
            local = Path(directory)

            def retrieve(machine, root, name):
                self.assertTrue(held[0], "The VM claim ended before evidence retrieval")
                events.append("retrieve")
                if not status_error:
                    self.assertFalse(progress, "Evidence retrieval began before the owned task completed")
                if fetch_error:
                    raise fetch_error
                target = local / name
                target.mkdir()
                (target / "stdout.log").write_bytes(output_bytes)
                (target / "stderr.log").write_bytes(error_bytes)
                return target

            with patch.object(sys, "argv", ["windows-vm.py", "check", *options]), \
                    patch.object(vm, "selected", return_value="owned"), patch.object(vm, "boot"), \
                    patch.object(vm, "claim", side_effect=claim), patch.object(vm, "sync_machine"), \
                    patch.object(vm, "prepare_rust"), patch.object(vm.secrets, "token_hex", return_value="owned-run"), \
                    patch.object(vm, "guest_script") as upload, patch.object(vm, "desktop") as launch, \
                    patch.object(vm, "guest", side_effect=guest), patch.object(vm, "retrieve", side_effect=retrieve) as fetch, \
                    patch.object(vm.time, "monotonic", side_effect=lambda: clock[0]), \
                    patch.object(vm.time, "sleep", side_effect=lambda seconds: clock.__setitem__(0, clock[0] + seconds)), \
                    patch.object(vm.sys, "stdout", stdout), patch.object(vm.sys, "stderr", stderr):
                error = None
                try:
                    vm.main()
                except SystemExit as failure:
                    error = failure.code
            stdout.flush()
            stderr.flush()
            self.assertEqual(stdout.buffer.getvalue(), b"" if fetch_error else output_bytes)
            forwarded_error = b"" if fetch_error else error_bytes
            captured_error = stderr.buffer.getvalue()
            self.assertEqual(captured_error[:len(forwarded_error)], forwarded_error)
            self.diagnostics = captured_error[len(forwarded_error):].decode("utf-8")
            fetch.assert_called_once()
            self.assertEqual(events, ["retrieve", "cleanup"])
            self.assertFalse(held[0])
        launch.assert_called_once_with("owned", f'-File "{vm.GUEST_REPO}\\artifacts\\windows\\vm-check\\check-owned-run\\check.ps1"', task="capycanvas-check-owned-run")
        upload.assert_called_once()
        script = upload.call_args.args[1]
        self.assertEqual(script.count("test-without-gpu.ps1' -Configuration "), 1)
        self.assertNotIn("-Skip", script)
        self.assertIn("[IO.File]::Move", script)
        self.assertIn("result.tmp','", script)
        self.assertIn("$code=$LASTEXITCODE", script)
        self.assertIn("exit $code", script)
        return error, script, polls, clock[0]

    def test_cli_defaults_to_release_and_debug_is_explicit(self):
        for options, configuration in (([], "Release"), (["--debug"], "Debug")):
            with self.subTest(configuration=configuration):
                error, script, _, _ = self.run_check(options)
                self.assertIsNone(error)
                self.assertIn(f"test-without-gpu.ps1' -Configuration {configuration} 1>", script)

    def test_normal_suite_nonzero_exit_is_preserved(self):
        error, _, polls, _ = self.run_check(progress=[
            {"state": "Running", "task_result": 267009, "started": True, "result": {"exit_code": 37}},
            {"state": "Ready", "task_result": 1, "started": True, "result": {"exit_code": 37}},
        ])
        self.assertEqual(error, 37)
        self.assertEqual(len(polls), 2)

    def test_stopped_task_without_terminal_receipt_fails(self):
        for started in (False, True):
            with self.subTest(started=started):
                error, _, polls, _ = self.run_check(progress=[{"state": "Ready", "task_result": 1, "started": started, "result": None}])
                self.assertEqual(error, "The Windows check task stopped without a terminal receipt (task result 1).")
                self.assertEqual(len(polls), 1)

    def test_ready_running_result_does_not_claim_completion(self):
        error, _, polls, _ = self.run_check(progress=[
            {"state": "Ready", "task_result": 267011, "started": False, "result": None},
            {"state": "Ready", "task_result": 267009, "started": False, "result": None},
            {"state": "Running", "task_result": 267009, "started": True, "result": None},
            {"state": "Ready", "task_result": 267009, "started": True, "result": None},
            {"state": "Ready", "task_result": 0, "started": True, "result": {"exit_code": 0}},
        ])
        self.assertIsNone(error)
        self.assertEqual(len(polls), 5)

    def test_terminal_receipt_waits_for_the_owned_task_to_finish(self):
        progress = [{"state": state, "task_result": result, "started": True, "result": {"exit_code": 0}}
                    for state, result in (("Running", 267009), ("Ready", 267009), ("Ready", 267011), ("Ready", 0))]
        error, _, polls, _ = self.run_check(progress=progress)
        self.assertIsNone(error)
        self.assertEqual(len(polls), 4)

    def test_terminal_receipt_does_not_renew_the_task_state_deadline(self):
        progress = [{"state": "Running", "task_result": 267009, "started": True, "result": {"exit_code": 0}}] * 37
        error, _, polls, elapsed = self.run_check(progress=progress)
        self.assertEqual(error, "The interactive Windows check task did not publish its startup or terminal receipt within three minutes.")
        self.assertEqual(len(polls), 37)
        self.assertEqual(elapsed, 180)

    def test_missing_startup_and_stale_stopped_state_are_bounded(self):
        for state, result, started in (("Ready", 267011, False), ("Running", 267009, False), ("Ready", 267009, True)):
            with self.subTest(state=state, result=result, started=started):
                progress = [{"state": state, "task_result": result, "started": started, "result": None}] * 37
                error, _, polls, elapsed = self.run_check(progress=progress)
                self.assertEqual(error, "The interactive Windows check task did not publish its startup or terminal receipt within three minutes.")
                self.assertEqual(len(polls), 37)
                self.assertEqual(elapsed, 180)

    def test_running_full_suite_has_no_added_deadline(self):
        progress = [{"state": "Running", "task_result": 267009, "started": True, "result": None}] * 40
        progress += [{"state": "Ready", "task_result": 267009, "started": True, "result": None},
                     {"state": "Ready", "task_result": 0, "started": True, "result": {"exit_code": 0}}]
        error, _, _, elapsed = self.run_check(progress=progress)
        self.assertIsNone(error)
        self.assertGreater(elapsed, 180)

    def test_status_transport_failure_preserves_evidence_and_error(self):
        error, _, _, _ = self.run_check(status_error=subprocess.CalledProcessError(15, ["ssh", "owned-status"], stderr="Lost connection"))
        self.assertEqual(error, "Exit status 15: ssh owned-status")

    def test_status_failure_survives_retrieval_and_cleanup_failures(self):
        error, _, _, _ = self.run_check(
            status_error=subprocess.CalledProcessError(15, ["ssh", "owned-status"]),
            fetch_error=SystemExit("Could not retrieve the VM test evidence."),
            cleanup_error=subprocess.CalledProcessError(19, ["ssh", "owned-cleanup"]))
        self.assertEqual(error, "Exit status 15: ssh owned-status")
        self.assertIn("Could not retrieve Windows check evidence: Could not retrieve the VM test evidence.", self.diagnostics)
        self.assertIn("Could not unregister the completed Windows check task:", self.diagnostics)

    def test_native_failure_survives_retrieval_failure(self):
        error, _, _, _ = self.run_check(
            progress=[{"state": "Ready", "task_result": 37, "started": True, "result": {"exit_code": 37}}],
            fetch_error=SystemExit("Could not retrieve the VM test evidence."))
        self.assertEqual(error, 37)
        self.assertIn("Could not retrieve Windows check evidence:", self.diagnostics)

    def test_retrieval_and_cleanup_errors_cannot_turn_success_green(self):
        for failures, expected in (({"fetch_error": SystemExit("Missing evidence")}, "Missing evidence"),
                                   ({"cleanup_error": subprocess.CalledProcessError(19, ["ssh", "owned-cleanup"])}, "Exit status 19: ssh owned-cleanup")):
            with self.subTest(expected=expected):
                error, _, _, _ = self.run_check(**failures)
                self.assertEqual(error, expected)


class GuestConnectionTests(unittest.TestCase):
    def test_powershell_install_is_pinned_and_verified(self):
        for path in vm.GUEST_FILES.iterdir():
            if path.is_file():
                self.assertNotIn(b"releases/" + b"latest", path.read_bytes(), path.name)
        prepare = (vm.GUEST_FILES / "prepare.ps1").read_text()
        self.assertLess(prepare.index("Get-FileHash"), prepare.index("msiexec.exe"))
        self.assertNotIn("msiexec", (vm.GUEST_FILES / "provision-server.ps1").read_text())

    def test_unreadable_boot_time_does_not_restart_or_mark_prepared(self):
        with TemporaryDirectory() as directory:
            machine = vm.Machine("owned", Path(directory))
            replies = [subprocess.CompletedProcess([], 255, stdout="", stderr="Disconnected"),
                       subprocess.CompletedProcess([], 0, stdout="", stderr=""),
                       subprocess.CompletedProcess([], 0, stdout="old-boot", stderr="")]
            with patch.object(vm, "prepare_logon"), patch.object(vm, "guest_script") as prepare, \
                    patch.object(vm, "guest", side_effect=replies) as guest:
                with self.assertRaisesRegex(SystemExit, r"Could not read the owned VM's boot time before restarting it\.$"):
                    vm.prepare(machine)
            prepare.assert_called_once()
            self.assertEqual(guest.call_count, 1)
            self.assertNotIn("Restart-Computer", guest.call_args.args[1])
            self.assertFalse(machine.prepared.exists())

    def test_ssh_checks_liveness_during_silent_remote_commands(self):
        with TemporaryDirectory() as directory, patch.object(vm, "RUNTIME", Path(directory) / "runtime"):
            machine = vm.Machine("owned", Path(directory) / "owned")
            machine.runtime.mkdir(parents=True)
            machine.ssh_port.write_text("22023")
            command = vm.ssh_command(machine, "Write-Output done")
        options = [command[index + 1] for index, part in enumerate(command[:-1]) if part == "-o"]
        self.assertIn("ServerAliveInterval=15", options)
        self.assertIn("ServerAliveCountMax=8", options)
        self.assertIn("ConnectTimeout=30", options)


class GpuLifecycleTests(unittest.TestCase):
    def setUp(self):
        self.directory = TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        runtime = self.root / "runtime"
        runtime.mkdir()
        firmware = self.root / "firmware.json"
        firmware.write_text(json.dumps({"code": "code.fd", "code_format": "raw", "vars_format": "raw"}))
        base = self.root / "base"
        base.mkdir()
        (base / "disk.qcow2").touch()
        patcher = patch.multiple(vm, RUNTIME=runtime, FIRMWARE=firmware, BASE=base, CPUS="12", MEMORY="24G")
        patcher.start()
        self.addCleanup(patcher.stop)
        self.machine = vm.Machine("review", self.root / "review")
        self.machine.directory.mkdir()
        self.machine.runtime.mkdir()

    def test_cli_gpu_claim_is_opt_in_and_accepts_an_explicit_pool_address(self):
        for arguments, expected in (([], None), (["--gpu"], "auto"),
                                    (["--gpu", "0000:03:00.0"], "0000:03:00.0")):
            with self.subTest(arguments=arguments), \
                    patch.object(sys, "argv", ["windows-vm.py", "--vm", "review", "start", *arguments]), \
                    patch.object(vm, "start") as start:
                vm.main()
            self.assertEqual(start.call_args.args[0].gpu, expected)

    def test_qmp_returns_command_result_after_events(self):
        stream = Mock()
        stream.readline.side_effect = [
            '{"QMP": {}}\n', '{"return": {}}\n',
            '{"event": "RESUME"}\n', '{"return": "bound forward"}\n']
        with patch.object(vm.socket, "socket") as socket:
            socket.return_value.__enter__.return_value.makefile.return_value = stream
            result = vm.qmp(self.machine, "human-monitor-command", **{"command-line": "info usernet"})
        self.assertEqual(result, "bound forward")
        commands = [json.loads(call.args[0]) for call in stream.write.call_args_list]
        self.assertEqual(commands, [{"execute": "qmp_capabilities"},
                                   {"execute": "human-monitor-command", "arguments": {"command-line": "info usernet"}}])

    def test_launch_passes_exact_gpu_functions_and_keeps_reservation_fd_in_qemu(self):
        gpu = SimpleNamespace(address="0000:03:00.0", functions=["0000:03:00.0", "0000:03:00.1"])
        with open(self.root / "reservation", "w+") as reservation, \
                patch.object(vm, "terminate"), patch.object(vm, "qmp", return_value="TCP[HOST_FORWARD] 12 127.0.0.1 2200 10.0.2.15 22 0 0"), \
                patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)) as run:
            vm.launch(self.machine, gpu=gpu, reservations=(reservation,))
            command = next(call for call in run.call_args_list if call.args[0] == "qemu-system-x86_64")
            self.assertEqual(command.kwargs["pass_fds"], (reservation.fileno(),))
            args = command.args
            self.assertEqual(args[args.index("-smp") + 1], "cpus=12,sockets=1,cores=12,threads=1")
            self.assertIn("q35-pcihost.pci-hole64-size=256G", args)
            self.assertIn("name=opt/ovmf/X-PciMmio64Mb,string=262144", args)
            self.assertIn(f"fd={reservation.fileno()},set=99,opaque=capycanvas-gpu-review", args)
            functions = [arg for arg in args if isinstance(arg, str) and arg.startswith("vfio-pci,")]
            self.assertEqual(functions, [
                "vfio-pci,host=0000:03:00.0,bus=gpuroot,addr=0x0.0,multifunction=on",
                "vfio-pci,host=0000:03:00.1,bus=gpuroot,addr=0x0.1,multifunction=on"])
        self.assertEqual(self.machine.gpu.read_text(), "0000:03:00.0\n")

    def test_launch_publishes_kernel_bound_ssh_port_after_qemu_starts(self):
        order = []
        self.machine.ssh_port.write_text("2200\n")

        def run(*args, **kwargs):
            self.assertFalse(self.machine.ssh_port.exists())
            if args[0] == "qemu-system-x86_64":
                self.assertIn("user,id=net,hostfwd=tcp:127.0.0.1:0-:22", args)
                self.machine.qemu_pid.write_text("43210\n")
                order.append("qemu")
            return subprocess.CompletedProcess(args, 0)

        def qmp(machine, command, **arguments):
            self.assertEqual(order, ["qemu"])
            self.assertEqual(machine.launched_pid, 43210)
            self.assertFalse(machine.ssh_port.exists())
            self.assertEqual(command, "human-monitor-command")
            self.assertEqual(arguments, {"command-line": "info usernet"})
            order.append("bound")
            return ("Hub -1 (net):\n"
                    "  Protocol[State] FD Source Address Port Dest. Address Port RecvQ SendQ\n"
                    "  UDP[HOST_FORWARD] 11 127.0.0.1 44000 10.0.2.15 22 0 0\n"
                    "  TCP[HOST_FORWARD] 12 127.0.0.1 45015 10.0.2.15 22 0 0\n"
                    "  TCP[ESTABLISHED] 13 127.0.0.1 45016 10.0.2.15 22 0 0\n"
                    "  TCP[HOST_FORWARD] 14 127.0.0.1 45017 10.0.2.15 80 0 0\n")

        with patch.object(vm.socket, "socket", side_effect=AssertionError("launch must let QEMU allocate the SSH port")), patch.object(vm, "terminate"), \
                patch.object(vm, "run", side_effect=run), patch.object(vm, "qmp", side_effect=qmp):
            vm.launch(self.machine)
        self.assertEqual(order, ["qemu", "bound"])
        self.assertEqual(self.machine.ssh_port.read_text(), "45015\n")

    def test_launch_rejects_unverified_ssh_forward_without_publishing_a_port(self):
        valid = "TCP[HOST_FORWARD] 12 127.0.0.1 45015 10.0.2.15 22 0 0"
        reports = (None, valid.replace("127.0.0.1", "0.0.0.0"),
                   valid.replace("45015", "0"), valid.replace("45015", "65536"),
                   valid.replace(" 22 ", " 80 "),
                   valid + "\n" + valid.replace("45015", "45016"))
        for report in reports:
            with self.subTest(report=report):
                self.machine.ssh_port.write_text("2200\n")
                self.machine.qemu_pid.write_text("43210\n")
                with patch.object(vm.socket, "socket", side_effect=AssertionError("launch must let QEMU allocate the SSH port")), patch.object(vm, "terminate"), \
                        patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)), \
                        patch.object(vm, "qmp", return_value=report), self.assertRaises(SystemExit):
                    vm.launch(self.machine)
                self.assertFalse(self.machine.ssh_port.exists())
                self.assertEqual(self.machine.launched_pid, 43210)

    def test_plain_launch_clears_old_gpu_metadata_and_inherits_no_reservation(self):
        self.machine.gpu.write_text("0000:03:00.0\n")
        with patch.object(vm, "terminate"), patch.object(vm, "qmp", return_value="TCP[HOST_FORWARD] 12 127.0.0.1 2200 10.0.2.15 22 0 0"), \
                patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)) as run:
            vm.launch(self.machine)
        command = next(call for call in run.call_args_list if call.args[0] == "qemu-system-x86_64")
        self.assertNotIn("pass_fds", command.kwargs)
        self.assertFalse(any(isinstance(arg, str) and arg.startswith("vfio-pci,") for arg in command.args))
        self.assertFalse(self.machine.gpu.exists())

    def test_launch_inherits_card_and_two_slot_descriptors(self):
        gpu = SimpleNamespace(address="0000:03:00.0", functions=["0000:03:00.0"])
        from contextlib import ExitStack
        with ExitStack() as stack:
            reservations = tuple(stack.enter_context(open(self.root / str(index), "w+")) for index in range(3))
            with patch.object(vm, "terminate"), patch.object(vm, "qmp", return_value="TCP[HOST_FORWARD] 12 127.0.0.1 2200 10.0.2.15 22 0 0"), \
                    patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)) as run:
                vm.launch(self.machine, gpu=gpu, reservations=reservations)
            command = next(call for call in run.call_args_list if call.args[0] == "qemu-system-x86_64")
            self.assertEqual(command.kwargs["pass_fds"], tuple(lock.fileno() for lock in reservations))
            self.assertEqual(command.args.count("-add-fd"), 3)

    def test_only_round_gpu_boot_reserves_two_cpu_slots_and_applies_display_scale(self):
        from contextlib import ExitStack
        with ExitStack() as stack:
            descriptors = tuple(stack.enter_context(open(self.root / f"gpu-{i}", "w+")) for i in range(3))
            for round_gpu in (False, True):
                display = {"success": True, "display": {"adapter": "NVIDIA", "primary": True,
                           "width": 2560, "height": 1600, "refreshHz": 120, "scalePercent": 150}}
                with self.subTest(round_gpu=round_gpu), \
                        patch.dict(os.environ, {"CAPYCANVAS_VM_ROUND_GPU": "1"} if round_gpu else {}, clear=True), \
                        patch.object(vm, "running", return_value=False), \
                        patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                        patch.object(vm.cpu_pool, "reserve", return_value=nullcontext((vm.cpu_pool.Slot(0, 8, "16G"), descriptors[1:]))) as reserve, \
                        patch.object(vm.gpu_pool, "reserve", return_value=nullcontext(("card", descriptors[0]))), \
                        patch.object(vm, "launch") as launch, patch.object(vm, "wait_for_ssh"), patch.object(vm, "prepare"), \
                        patch.object(vm, "prepare_gpu_driver"), patch.object(vm, "prepare_gpu_display", return_value=display):
                    vm.boot_locked(self.machine, False, "auto")
                self.assertEqual(launch.call_args.kwargs["reservations"], descriptors if round_gpu else descriptors[:1])
                if round_gpu:
                    reserve.assert_called_once_with(vm.STATE, self.machine.name, vm.ROOT, slot_count=2)
                else:
                    reserve.assert_not_called()

    def test_round_pool_refusal_precedes_card_claim_and_gpu_launch(self):
        with patch.dict(os.environ, {"CAPYCANVAS_VM_ROUND_GPU": "1"}), \
                patch.object(vm, "running", return_value=False), \
                patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                patch.object(vm.cpu_pool, "reserve", side_effect=vm.cpu_pool.Unavailable("Need 2 free slots")), \
                patch.object(vm.gpu_pool, "reserve") as gpu, patch.object(vm, "launch") as launch, \
                self.assertRaisesRegex(vm.cpu_pool.Unavailable, "Need 2"):
            vm.boot_locked(self.machine, False, "auto")
        gpu.assert_not_called()
        launch.assert_not_called()

    def test_round_rejects_pool_geometry_that_does_not_aggregate_to_eight_sixteen(self):
        for cpus, memory in ((4, "8G"), (16, "32G")):
            with self.subTest(cpus=cpus, memory=memory), \
                    patch.dict(os.environ, {"CAPYCANVAS_VM_ROUND_GPU": "1"}), \
                    patch.object(vm, "running", return_value=False), \
                    patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                    patch.object(vm.cpu_pool, "reserve", return_value=nullcontext((vm.cpu_pool.Slot(0, cpus, memory), ()))), \
                    patch.object(vm.gpu_pool, "reserve") as gpu, patch.object(vm, "launch") as launch, \
                    self.assertRaisesRegex(ValueError, "two 4-vCPU / 8-GiB"):
                vm.boot_locked(self.machine, False, "auto")
            gpu.assert_not_called()
            launch.assert_not_called()

    def test_round_scale_is_applied_once_after_prepare_then_verified_after_restart(self):
        order = []
        normal = {"success": True, "display": {"adapter": "NVIDIA", "primary": True,
                  "width": 2560, "height": 1600, "refreshHz": 120, "scalePercent": 150}}
        def display(machine, fixture_scale=None):
            order.append("scale" if fixture_scale else "display")
            return {**normal, "restart_required": True} if fixture_scale else normal
        with patch.dict(os.environ, {"CAPYCANVAS_VM_ROUND_GPU": "1"}), \
                patch.object(vm, "running", return_value=False), \
                patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                patch.object(vm.cpu_pool, "reserve", return_value=nullcontext((vm.cpu_pool.Slot(0, 8, "16G"), ()))), \
                patch.object(vm.gpu_pool, "reserve", return_value=nullcontext(("card", None))), \
                patch.object(vm, "launch"), patch.object(vm, "wait_for_ssh"), \
                patch.object(vm, "prepare", side_effect=lambda machine: order.append("prepare")), \
                patch.object(vm, "prepare_gpu_driver", side_effect=lambda machine: order.append("driver")), \
                patch.object(vm, "prepare_gpu_display", side_effect=display), \
                patch.object(vm, "restart", side_effect=lambda machine: order.append("restart")):
            vm.boot_locked(self.machine, False, "auto")
        self.assertEqual(order, ["prepare", "driver", "display", "scale", "restart", "display"])
        self.assertTrue((self.machine.directory / "fixture-scale-change.json").exists())

    def test_failed_qemu_launch_cleans_up_its_tpm(self):
        def run(*args, **kwargs):
            if args[0] == "qemu-system-x86_64":
                raise subprocess.CalledProcessError(1, args)
            return subprocess.CompletedProcess(args, 0)
        with patch.object(vm, "terminate") as terminate, patch.object(vm, "qmp", return_value="TCP[HOST_FORWARD] 12 127.0.0.1 2200 10.0.2.15 22 0 0"), \
                patch.object(vm, "run", side_effect=run), self.assertRaises(subprocess.CalledProcessError):
            vm.launch(self.machine)
        self.assertEqual(terminate.call_count, 2)
        self.assertEqual(terminate.call_args.args, (self.machine.tpm_pid, "swtpm"))

    def test_two_starting_processes_cannot_modify_the_same_vm(self):
        with open(self.machine.runtime / "boot-lock", "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with patch.object(vm, "boot_locked") as boot, self.assertRaisesRegex(SystemExit, "already starting"):
                vm.boot(self.machine, False, "auto")
            boot.assert_not_called()

    def test_two_service_launchers_cannot_stop_or_replace_each_other(self):
        with open(self.machine.runtime / "service-lock", "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with patch.object(vm, "start_gpu_service_locked") as start, \
                    self.assertRaisesRegex(SystemExit, "already starting"):
                vm.start_gpu_service(self.machine, SimpleNamespace(gpu="auto", gui=False))
            start.assert_not_called()

    def test_running_software_vm_cannot_claim_a_gpu_without_stopping(self):
        with patch.object(vm, "running", return_value=True), \
                self.assertRaisesRegex(SystemExit, "running without a reserved GPU"):
            vm.boot_locked(self.machine, False, "auto")

    def test_running_gpu_vm_cannot_silently_change_an_explicit_card_request(self):
        self.machine.gpu.write_text("0000:03:00.0\n")
        with patch.object(vm, "running", return_value=True), patch.object(vm, "prepare_gpu_display") as display:
            vm.boot_locked(self.machine, False, "auto")
            vm.boot_locked(self.machine, False, "0000:03:00.0")
            vm.boot_locked(self.machine, False, None)
            self.assertEqual(display.call_count, 3)
            with self.assertRaises(SystemExit):
                vm.boot_locked(self.machine, False, "0000:04:00.0")

    def test_fresh_gpu_boot_prepares_display_after_driver_restart(self):
        order = []
        with patch.object(vm, "running", return_value=False), \
                patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                patch.object(vm.gpu_pool, "reserve", return_value=nullcontext(("card", None))), \
                patch.object(vm, "launch"), patch.object(vm, "wait_for_ssh"), patch.object(vm, "prepare"), \
                patch.object(vm, "prepare_gpu_driver", side_effect=lambda machine: order.append("driver")), \
                patch.object(vm, "prepare_gpu_display", side_effect=lambda machine: order.append("display")):
            vm.boot_locked(self.machine, False, "auto")
        self.assertEqual(order, ["driver", "display"])

    def test_software_boot_does_not_install_a_hardware_display_task(self):
        with patch.object(vm, "running", return_value=False), patch.object(vm, "launch"), \
                patch.object(vm, "wait_for_ssh"), patch.object(vm, "prepare"), \
                patch.object(vm, "prepare_gpu_display") as display:
            vm.boot_locked(self.machine, False, None)
        display.assert_not_called()

    def test_display_task_restores_at_logon_and_stages_outside_synced_tree(self):
        record = {"success": True, "display": {"adapter": "NVIDIA assigned card", "primary": True,
                   "width": 1920, "height": 1200, "refreshHz": 120}}
        with patch.object(vm, "DISPLAY", "1920x1200"), \
                patch.object(vm, "guest", return_value=SimpleNamespace(stdout=json.dumps(record))) as guest, \
                patch.object(vm, "guest_script") as script:
            vm.prepare_gpu_display(self.machine)
        self.assertEqual(json.loads((self.machine.directory / "display.json").read_text()), record)
        self.assertEqual(sum("input" in call.kwargs for call in guest.call_args_list), 0)
        for name, call in zip(("hardware-display.cs", "hardware-display.ps1"), script.call_args_list[1:3]):
            self.assertIn(f"C:\\capycanvas-vm-display\\{name}", call.args[1])
            encoded = call.args[1].split("FromBase64String('")[1].split("')")[0]
            self.assertEqual(base64.b64decode(encoded), (vm.GUEST_FILES / name).read_bytes())
        command = script.call_args.args[1]
        self.assertIn("C:\\capycanvas-vm-display", command)
        self.assertIn("-AtLogOn -User capy", command)
        self.assertIn("-RunLevel Highest", command)
        self.assertIn("-Width 1920 -Height 1200", command)
        self.assertIn("Remove-Item -LiteralPath $receipt", command)

    def test_display_receipt_rejects_software_primary_wrong_size_and_refresh(self):
        display = {"adapter": "NVIDIA assigned card", "primary": True,
                   "width": 2560, "height": 1600, "refreshHz": 120}
        for change in ({"adapter": "Microsoft Basic Display"}, {"primary": False},
                       {"width": 1920}, {"refreshHz": 60}):
            with self.subTest(change=change), patch.object(vm, "DISPLAY", "2560x1600"), \
                    patch.object(vm, "guest", return_value=SimpleNamespace(stdout=json.dumps(
                        {"success": True, "display": {**display, **change}}))), \
                    patch.object(vm, "guest_script"), self.assertRaises(SystemExit):
                vm.prepare_gpu_display(self.machine)
        self.assertFalse((self.machine.directory / "display.json").exists())

    def test_insufficient_locked_memory_fails_before_claiming_a_card_or_launching(self):
        with patch.object(vm, "running", return_value=False), \
                patch.object(vm.resource, "getrlimit", return_value=(8 * 1024 * 1024,) * 2), \
                patch.object(vm.gpu_pool, "reserve") as reserve, patch.object(vm, "launch") as launch, \
                self.assertRaisesRegex(SystemExit, "unlimited locked memory"):
            vm.boot_locked(self.machine, False, "auto")
        reserve.assert_not_called()
        launch.assert_not_called()

    def test_gpu_shutdown_timeout_does_not_force_qmp_quit(self):
        self.machine.gpu.write_text("0000:03:00.0\n")
        with patch.object(vm, "process", return_value=123), patch.object(vm, "wait_for_exit", return_value=False), \
                patch.object(vm, "qmp") as qmp, self.assertRaisesRegex(SystemExit, "reservation remain running"):
            vm.stop_machine(self.machine)
        self.assertEqual([call.args[1] for call in qmp.call_args_list], ["system_powerdown"])

    def test_software_shutdown_timeout_retains_existing_bounded_force_quit(self):
        with patch.object(vm, "process", return_value=123), patch.object(vm, "wait_for_exit", side_effect=[False, True]), \
                patch.object(vm, "qmp") as qmp:
            vm.stop_machine(self.machine)
        self.assertEqual([call.args[1] for call in qmp.call_args_list], ["system_powerdown", "quit"])

    def test_live_gpu_vm_is_retained_when_startup_checks_fail(self):
        args = SimpleNamespace(vm="review", gpu="auto", gui=False)
        with patch.object(vm, "selected", return_value=self.machine), patch.object(vm, "running", return_value=True), \
                patch.dict(os.environ, {"CAPYCANVAS_VM_GPU_SERVICE": "1"}), \
                patch.object(vm, "boot", side_effect=SystemExit("SSH did not become available")), \
                patch.object(vm, "stop_machine") as stop, patch.object(sys, "stderr"):
            vm.start(args)
        self.assertIn("SSH did not become available", (self.machine.runtime / "startup-error").read_text())
        stop.assert_not_called()

    def test_failed_start_without_a_running_qemu_fails_and_records_its_cause(self):
        args = SimpleNamespace(vm="review", gpu="auto", gui=False)
        with patch.object(vm, "selected", return_value=self.machine), patch.object(vm, "running", return_value=False), \
                patch.dict(os.environ, {"CAPYCANVAS_VM_GPU_SERVICE": "1"}), \
                patch.object(vm, "boot", side_effect=RuntimeError("No GPU is free")), \
                self.assertRaisesRegex(RuntimeError, "No GPU is free"):
            vm.start(args)
        self.assertEqual((self.machine.runtime / "startup-error").read_text(), "No GPU is free")

    def test_full_pool_creates_no_vm_disk(self):
        machine = vm.Machine("fresh", self.root / "fresh")
        with patch.object(vm, "running", return_value=False), \
                patch.object(vm.resource, "getrlimit", return_value=(vm.resource.RLIM_INFINITY,) * 2), \
                patch.object(vm.gpu_pool, "reserve", side_effect=RuntimeError("No GPU is free")), \
                patch.object(vm, "run") as run, patch.object(vm, "launch") as launch, \
                self.assertRaisesRegex(RuntimeError, "No GPU is free"):
            vm.boot_locked(machine, False, "auto")
        self.assertFalse(machine.directory.exists())
        run.assert_not_called()
        launch.assert_not_called()

    def test_gpu_start_uses_a_service_once_and_software_start_does_not(self):
        for gpu, service_environment, use_service in (("auto", False, True),
                                                     ("0000:03:00.0", True, False),
                                                     (None, False, False)):
            with self.subTest(gpu=gpu, service_environment=service_environment), \
                    patch.dict(os.environ, {"CAPYCANVAS_VM_GPU_SERVICE": "1"} if service_environment else {}, clear=True), \
                    patch.object(vm, "selected", return_value=self.machine), patch.object(vm, "running", return_value=False), \
                    patch.object(vm, "start_gpu_service") as service, patch.object(vm, "boot") as boot, patch("builtins.print"):
                args = SimpleNamespace(vm="review", gpu=gpu, gui=False)
                vm.start(args)
            if use_service:
                service.assert_called_once_with(self.machine, args)
                boot.assert_not_called()
            else:
                service.assert_not_called()
                boot.assert_called_once_with(self.machine, False, gpu)

    def test_running_vm_is_never_replaced_by_a_new_service(self):
        with patch.object(vm, "running", return_value=True), patch.object(vm, "start_gpu_service_locked") as start, \
                self.assertRaisesRegex(SystemExit, "another process"):
            vm.start_gpu_service(self.machine, SimpleNamespace(gpu="auto", gui=False))
        start.assert_not_called()

    def test_gpu_service_preserves_qemu_on_failed_stop_and_propagates_resources(self):
        state = self.root / "state $dollar with spaces"
        error = self.machine.runtime / "startup-error"
        error.write_text("old startup failure")
        with patch.multiple(vm, STATE=state, DISPLAY="2560x1600"), \
                patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0)) as run:
            vm.start_gpu_service_locked(self.machine, SimpleNamespace(gpu="0000:03:00.0", gui=True))
        self.assertFalse(error.exists())
        self.assertEqual(run.call_args_list[0].args[:3], ("systemctl", "--user", "stop"))
        command = run.call_args.args
        self.assertEqual(command[0], "systemd-run")
        for property in ("Type=oneshot", "RemainAfterExit=yes", "LimitMEMLOCK=infinity", "KillMode=process",
                         "TimeoutStartSec=45min"):
            self.assertIn(f"--property={property}", command)
        self.assertIn(f"--setenv=CAPYCANVAS_VM_DIR={state}", command)
        self.assertIn("--setenv=CAPYCANVAS_VM_CPUS=12", command)
        self.assertIn("--setenv=CAPYCANVAS_VM_MEMORY=24G", command)
        self.assertIn("--setenv=CAPYCANVAS_VM_GPU_SERVICE=1", command)
        self.assertEqual(command[-4:], ("start", "--gpu", "0000:03:00.0", "--gui"))

    def test_gpu_service_reports_child_startup_error_after_systemd_success(self):
        def run(*args, **kwargs):
            if args[0] == "systemd-run":
                (self.machine.runtime / "startup-error").write_text("GPU driver install failed")
            return subprocess.CompletedProcess(args, 0)
        with patch.object(vm, "run", side_effect=run), self.assertRaisesRegex(SystemExit, "driver install failed"):
            vm.start_gpu_service_locked(self.machine, SimpleNamespace(gpu="auto", gui=False))

    def test_gpu_service_failure_reports_the_child_cause(self):
        def run(*args, **kwargs):
            if args[0] == "systemd-run":
                (self.machine.runtime / "startup-error").write_text("No GPU is free and accessible")
                return subprocess.CompletedProcess(args, 1)
            return subprocess.CompletedProcess(args, 0)
        with patch.object(vm, "run", side_effect=run), self.assertRaisesRegex(SystemExit, "^No GPU is free"):
            vm.start_gpu_service_locked(self.machine, SimpleNamespace(gpu="auto", gui=False))
        with patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 1)), \
                self.assertRaisesRegex(SystemExit, "journalctl --user -u capy-vm-"):
            vm.start_gpu_service_locked(self.machine, SimpleNamespace(gpu="auto", gui=False))

    def test_gpu_unit_is_distinct_for_each_state_directory(self):
        with patch.object(vm, "STATE", self.root / "one"):
            first = vm.gpu_unit(self.machine)
        with patch.object(vm, "STATE", self.root / "two"):
            second = vm.gpu_unit(self.machine)
        self.assertNotEqual(first, second)


class GpuDriverTests(unittest.TestCase):
    def setUp(self):
        self.directory = TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.driver = self.root / "vendor bundle"
        self.driver.mkdir()
        self.inf = self.driver / "display.INF"
        self.inf.write_text("vendor display driver")
        (self.driver / "display.cat").write_bytes(b"catalog")
        self.machine = SimpleNamespace(directory=self.root / "machine")
        self.machine.directory.mkdir()
        self.stamp = self.machine.directory / "gpu-driver"
        self.archive = Mock(stdout=io.BytesIO(b"driver archive"))
        self.archive.wait.return_value = 0
        for patcher in (patch.object(vm.gpu_pool, "configuration", return_value={"guest_driver": str(self.driver)}),
                        patch.object(vm.subprocess, "Popen", return_value=self.archive),
                        patch.object(vm, "guest", return_value=subprocess.CompletedProcess([], 0)),
                        patch.object(vm, "guest_script"), patch.object(vm, "restart")):
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_unconfigured_driver_does_not_touch_the_guest(self):
        with patch.object(vm.gpu_pool, "configuration", return_value={}), patch("builtins.print"):
            vm.prepare_gpu_driver(self.machine)
        vm.guest.assert_not_called()
        vm.restart.assert_not_called()
        vm.subprocess.Popen.assert_not_called()

    def test_missing_inf_fails_before_copy_or_guest_changes(self):
        self.inf.unlink()
        with self.assertRaisesRegex(SystemExit, "bundle is unavailable"):
            vm.prepare_gpu_driver(self.machine)
        vm.guest.assert_not_called()
        vm.guest_script.assert_not_called()
        self.assertFalse(self.stamp.exists())

    def test_successful_install_is_cached_until_vendor_catalog_changes(self):
        vm.prepare_gpu_driver(self.machine)
        installed = self.stamp.read_text()
        self.assertEqual(len(installed.strip()), 64)
        self.assertTrue(self.archive.stdout.closed)
        self.archive.wait.assert_called_once_with()
        vm.guest_script.assert_called_once()
        vm.restart.assert_called_once_with(self.machine)
        for mock in (vm.guest, vm.guest_script, vm.restart, vm.subprocess.Popen):
            mock.reset_mock()
        vm.prepare_gpu_driver(self.machine)
        for mock in (vm.guest, vm.guest_script, vm.restart, vm.subprocess.Popen):
            mock.assert_not_called()
        (self.driver / "display.cat").write_bytes(b"updated vendor catalog")
        self.archive.stdout = io.BytesIO(b"updated archive")
        vm.prepare_gpu_driver(self.machine)
        self.assertNotEqual(self.stamp.read_text(), installed)
        vm.restart.assert_called_once_with(self.machine)

    def test_failed_guest_staging_closes_and_reaps_archive_without_stamping(self):
        vm.guest.side_effect = [subprocess.CompletedProcess([], 0), subprocess.CalledProcessError(255, "ssh")]
        with self.assertRaises(subprocess.CalledProcessError):
            vm.prepare_gpu_driver(self.machine)
        self.assertTrue(self.archive.stdout.closed)
        self.archive.wait.assert_called_once_with()
        vm.guest_script.assert_not_called()
        vm.restart.assert_not_called()
        self.assertFalse(self.stamp.exists())

    def test_failed_archive_or_guest_copy_cannot_install_or_stamp_the_driver(self):
        for archive_code, guest_code in ((1, 0), (0, 1)):
            with self.subTest(archive=archive_code, guest=guest_code):
                self.archive.stdout = io.BytesIO(b"archive")
                self.archive.wait.return_value = archive_code
                vm.guest.return_value = subprocess.CompletedProcess([], guest_code)
                with self.assertRaisesRegex(SystemExit, "Could not stage"):
                    vm.prepare_gpu_driver(self.machine)
                self.assertFalse(self.stamp.exists())
                vm.guest_script.assert_not_called()
                vm.restart.assert_not_called()

    def test_failed_install_or_restart_never_publishes_a_completed_driver_stamp(self):
        for stage in (vm.guest_script, vm.restart):
            with self.subTest(stage=stage):
                self.archive.stdout = io.BytesIO(b"archive")
                stage.side_effect = RuntimeError("driver preparation failed")
                try:
                    with self.assertRaisesRegex(RuntimeError, "preparation failed"):
                        vm.prepare_gpu_driver(self.machine)
                    self.assertFalse(self.stamp.exists())
                finally:
                    stage.side_effect = None


class ProcessOwnershipTests(unittest.TestCase):
    def test_same_process_name_is_insufficient_to_claim_a_reused_pid(self):
        pidfile = Path("/owned/vm/qemu.pid")
        def text(path, *args, **kwargs):
            return "123\n" if path == pidfile else "qemu-system-x86\n"
        for command, expected in ((b"qemu-system-x86_64\0-pidfile\0/owned/vm/qemu.pid\0", 123),
                                  (b"qemu-system-x86_64\0-pidfile\0/other/vm/qemu.pid\0", None),
                                  (b"qemu-system-x86_64\0-pidfile\0/owned/vm/qemu.pid-copy\0", None)):
            with self.subTest(command=command), patch.object(vm.Path, "read_text", text), \
                    patch.object(vm.Path, "read_bytes", return_value=command):
                self.assertEqual(vm.process(pidfile, "qemu-system-x86"), expected)

    def test_swtpm_ownership_uses_the_full_pidfile_argument(self):
        pidfile = Path("/owned/vm/swtpm.pid")
        def text(path, *args, **kwargs):
            return "456\n" if path == pidfile else "swtpm\n"
        with patch.object(vm.Path, "read_text", text), patch.object(vm.Path, "read_bytes", return_value=(
                b"swtpm\0socket\0--pid\0file=/owned/vm/swtpm.pid\0")):
            self.assertEqual(vm.process(pidfile, "swtpm"), 456)


class FixtureBuildTests(unittest.TestCase):
    def setUp(self):
        rust = patch.object(vm, "prepare_rust")
        rust.start()
        self.addCleanup(rust.stop)
        self.directory = TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.machine = SimpleNamespace(directory=Path(self.directory.name))
        self.hashes = {"apps/layer-windows/CanvasWindow.cpp": "native", "Cargo.lock": "rust"}
        self.files = {"CapyCanvas.exe": "executable", "layer_windows.dll": "core"}

    def test_build_modes_keep_separate_outputs_and_provenance(self):
        for profile in ("release", "dev-perf"):
            suffix = "" if profile == "release" else f"-{profile}"
            for hardware, output, mode in ((False, vm.SOFTWARE_BUILD, "software"),
                                           (True, vm.HARDWARE_BUILD, "hardware")):
                intermediate = output + ".obj"
                output += suffix
                with self.subTest(hardware=hardware, profile=profile), patch.object(vm, "guest") as guest, \
                        patch.object(vm, "build_files", return_value=self.files) as files:
                    directory, record = vm.fixture_build(self.machine, self.hashes, False, hardware, profile)
                self.assertEqual(directory, output)
                command = guest.call_args.args[1]
                self.assertIn(f"-Configuration Release -RustProfile {profile}", command)
                self.assertIn(f"-OutputDirectory '{output}'", command)
                self.assertIn(f"-IntermediateDirectory '{intermediate}'", command)
                self.assertEqual("-SoftwareAdapterTests" in command, not hardware)
                self.assertEqual(record, {"profile": profile, "inputs": self.hashes, "files": self.files})
                self.assertEqual(json.loads((self.machine.directory / f"{mode}-build{suffix}.json").read_text()), record)
                files.assert_called_once_with(self.machine, output)

    def test_failed_rebuild_invalidates_old_record_before_launching_build(self):
        for hardware, filename in ((False, "software-build.json"), (True, "hardware-build.json")):
            with self.subTest(hardware=hardware):
                path = self.machine.directory / filename
                path.write_text(json.dumps({"inputs": self.hashes, "files": self.files}))
                def build(*args, **kwargs):
                    self.assertFalse(path.exists())
                    raise subprocess.CalledProcessError(1, "build")
                with patch.object(vm, "guest", side_effect=build), patch.object(vm, "build_files") as files, \
                        self.assertRaises(subprocess.CalledProcessError):
                    vm.fixture_build(self.machine, self.hashes, False, hardware)
                self.assertFalse(path.exists())
                files.assert_not_called()

    def test_no_build_never_reuses_another_adapter_modes_record(self):
        (self.machine.directory / "software-build.json").write_text(json.dumps({"inputs": self.hashes, "files": self.files}))
        with patch.object(vm, "guest") as guest, patch.object(vm, "build_files", return_value=self.files), \
                self.assertRaisesRegex(SystemExit, "rerun without --no-build"):
            vm.fixture_build(self.machine, self.hashes, True, True)
        guest.assert_not_called()

    def test_no_build_requires_matching_synced_inputs_and_current_guest_binaries(self):
        record = {"profile": "release", "inputs": self.hashes, "files": self.files}
        path = self.machine.directory / "hardware-build.json"
        path.write_text(json.dumps(record))
        with patch.object(vm, "guest") as guest, patch.object(vm, "build_files", return_value=self.files):
            self.assertEqual(vm.fixture_build(self.machine, self.hashes, True, True), (vm.HARDWARE_BUILD, record))
            with self.assertRaises(SystemExit):
                vm.fixture_build(self.machine, {**self.hashes, "Cargo.lock": "changed"}, True, True)
        with patch.object(vm, "guest") as guest, patch.object(vm, "build_files", return_value={**self.files, "layer_windows.dll": "stale"}), \
                self.assertRaises(SystemExit):
            vm.fixture_build(self.machine, self.hashes, True, True)
        guest.assert_not_called()
        self.assertEqual(json.loads(path.read_text()), record)

    def test_no_build_rejects_another_profile_even_with_identical_sources_and_binaries(self):
        record = {"profile": "release", "inputs": self.hashes, "files": self.files}
        (self.machine.directory / "hardware-build.json").write_text(json.dumps(record))
        with patch.object(vm, "build_files", return_value=self.files), self.assertRaises(SystemExit):
            vm.fixture_build(self.machine, self.hashes, True, True, "dev-perf")
        (self.machine.directory / "hardware-build-dev-perf.json").write_text(json.dumps(record))
        with patch.object(vm, "build_files", return_value=self.files), self.assertRaises(SystemExit):
            vm.fixture_build(self.machine, self.hashes, True, True, "dev-perf")


class GpuCheckTests(unittest.TestCase):
    def setUp(self):
        self.directory = TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.local = Path(self.directory.name)
        self.machine = SimpleNamespace(name="review")
        self.args = SimpleNamespace(vm="review", no_build=True)
        self.hashes = {"crates/layer-ui/src/session.rs": "synced"}
        self.record = {"inputs": self.hashes, "files": {"CapyCanvas.exe": "native"}}
        for patcher in (patch.object(vm, "start"), patch.object(vm, "selected", return_value=self.machine),
                        patch.object(vm, "claim", return_value=io.StringIO()),
                        patch.object(vm, "run", return_value=subprocess.CompletedProcess([], 0, "revision\n")),
                        patch.object(vm, "sync_machine", return_value=self.hashes),
                        patch.object(vm, "fixture_build", return_value=(vm.HARDWARE_BUILD, self.record)),
                        patch.object(vm, "guest", return_value=subprocess.CompletedProcess([], 0)),
                        patch.object(vm, "retrieve", return_value=self.local), patch("builtins.print")):
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_gpu_check_claims_hardware_and_preserves_complete_build_provenance(self):
        vm.gpu_check(self.args)
        startup = vm.start.call_args.args[0]
        self.assertEqual((startup.vm, startup.gpu, startup.gui), ("review", "auto", False))
        vm.claim.assert_called_once_with(self.machine)
        vm.fixture_build.assert_called_once_with(self.machine, self.hashes, True, True)
        command = vm.guest.call_args.args[1]
        self.assertIn("test-with-gpu.ps1", command)
        self.assertIn(f"-BuildDirectory '{vm.HARDWARE_BUILD}'", command)
        self.assertFalse(vm.guest.call_args.kwargs["check"])
        self.assertEqual(json.loads((self.local / "provenance.json").read_text()),
                         {"revision": "revision", "source": self.hashes, "build": self.record})

    def test_failed_hardware_suite_still_retrieves_evidence_and_provenance(self):
        vm.guest.return_value = subprocess.CompletedProcess([], 9)
        with self.assertRaisesRegex(SystemExit, "Hardware GPU tests failed.*9"), \
                patch.object(vm, "stop_machine") as stop:
            vm.gpu_check(self.args)
        vm.retrieve.assert_called_once()
        self.assertTrue((self.local / "provenance.json").exists())
        stop.assert_not_called()

    def test_exclusive_claim_failure_prevents_sync_build_and_guest_test_commands(self):
        vm.claim.side_effect = SystemExit("Another command is using this VM")
        with self.assertRaisesRegex(SystemExit, "Another command"):
            vm.gpu_check(self.args)
        for mock in (vm.sync_machine, vm.fixture_build, vm.guest, vm.retrieve):
            mock.assert_not_called()

    def test_failed_build_never_runs_or_reports_hardware_tests(self):
        vm.fixture_build.side_effect = subprocess.CalledProcessError(1, "build")
        with self.assertRaises(subprocess.CalledProcessError):
            vm.gpu_check(self.args)
        vm.guest.assert_not_called()
        vm.retrieve.assert_not_called()
        self.assertFalse((self.local / "provenance.json").exists())


class FixtureRunnerTests(unittest.TestCase):
    def test_cli_profile_defaults_and_incremental_override(self):
        for arguments, profile in (([], "release"), (["--profile", "dev-perf"], "dev-perf")):
            with patch.object(sys, "argv", ["windows-vm.py", "fixtures", *arguments]), \
                    patch.object(vm, "fixtures") as fixtures:
                vm.main()
            self.assertEqual(fixtures.call_args.args[0].profile, profile)
        with patch.object(sys, "argv", ["windows-vm.py", "fixtures", "--profile", "debug"]), \
                patch.object(vm, "fixtures") as fixtures, patch.object(sys, "stderr"), \
                self.assertRaises(SystemExit):
            vm.main()
        fixtures.assert_not_called()

    def test_cli_timeout_defaults_and_bounded_override(self):
        for arguments, minutes in (([], 20), (["--timeout-minutes", "90"], 90)):
            with patch.object(sys, "argv", ["windows-vm.py", "fixtures", "localization", *arguments]), \
                    patch.object(vm, "fixtures") as fixtures:
                vm.main()
            args = fixtures.call_args.args[0]
            self.assertEqual(args.timeout_minutes, minutes)
            self.assertEqual(args.names, ["localization"])
        for value in ("0", "-1", "1441", "invalid"):
            with patch.object(sys, "argv", ["windows-vm.py", "fixtures", "--timeout-minutes", value]), \
                    patch.object(vm, "fixtures") as fixtures, patch.object(sys, "stderr"), \
                    self.assertRaises(SystemExit):
                vm.main()
            fixtures.assert_not_called()

    def test_no_build_rejects_changed_sources_and_binaries(self):
        inputs = vm.build_inputs({"apps/layer-windows/CanvasWindow.cpp": "original",
                                  "assets/locales/ja/commands.ftl": "original-catalog"})
        files = {"CapyCanvas.exe": "exe", "layer_windows.dll": "rust"}
        record = {"profile": "release", "inputs": inputs, "files": files}
        vm.validate_build(record, inputs, files)
        for candidate, artifacts in (({**inputs, "Cargo.lock": "new"}, files),
                                     (vm.build_inputs({**inputs, "assets/locales/ja/commands.ftl": "edited-catalog"}), files),
                                     (inputs, {**files, "layer_windows.dll": "changed"})):
            with self.assertRaises(SystemExit):
                vm.validate_build(record, candidate, artifacts)
        with self.assertRaises(SystemExit):
            vm.validate_build(None, inputs, files)

    def test_fixture_only_edits_can_reuse_builds(self):
        source = {"Cargo.lock": "lock", "crates/layer-ui/src/lib.rs": "rust",
                  "apps/layer-windows/UiControls.h": "header",
                  "apps/layer-windows/scripts/build.ps1": "build",
                  "apps/layer-windows/scripts/stage-assets.ps1": "staging",
                  "assets/icons/layer-select-symbolic.svg": "icon",
                  "assets/filter-previews/curves.png": "preview",
                  "assets/locales/en/commands.ftl": "catalog",
                  "apps/layer-windows/scripts/exercise-layers.ps1": "fixture"}
        changed = {**source, "apps/layer-windows/scripts/exercise-layers.ps1": "fixed",
                   "apps/layer-windows/scripts/CapyUia.ps1": "helper",
                   "apps/layer-windows/scripts/CanvasTouchDriver.cs": "input"}
        self.assertEqual(vm.build_inputs(source), vm.build_inputs(changed))
        for name in list(source)[:-1]:
            self.assertNotEqual(vm.build_inputs(source), vm.build_inputs({**source, name: "changed"}))

    def test_empty_missing_and_duplicate_results_cannot_pass(self):
        plan = {"runs": ["layers", "header:pen"]}
        vm.validate_results(plan, [{"name": name} for name in plan["runs"]])
        for names in ([], ["layers"], ["layers", "layers"], ["layers", "header:pen", "layers"]):
            with self.assertRaises(SystemExit):
                vm.validate_results(plan, [{"name": name} for name in names])
        with self.assertRaises(SystemExit):
            vm.validate_results({"runs": []}, [])

    def test_monitor_reads_powershell_raw_log_and_requires_completion(self):
        plan = {"runs": ["layers", "header:pen"], "timeout_minutes": 20}
        rows = [{"name": name, "exit": 0, "seconds": 1} for name in plan["runs"]]
        progress = {"plan": plan, "log": "\r\n".join(map(json.dumps, rows)), "complete": True, "runner": False}
        output = subprocess.CompletedProcess([], 0, json.dumps(progress))
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", return_value=output):
            results, actual_plan, failure = vm.wait_for_fixtures(None, "review")
        self.assertEqual(results, rows)
        self.assertEqual(actual_plan, plan)
        self.assertIsNone(failure)
        progress["complete"] = False
        output.stdout = json.dumps(progress)
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", return_value=output):
            _, _, failure = vm.wait_for_fixtures(None, "review")
        self.assertIn("stopped before completing", failure)

    def test_runner_error_is_reported_without_hiding_the_failure(self):
        progress = {"plan": None, "log": None, "complete": False, "error": "Unknown fixture: absent", "runner": False}
        with patch.object(vm.time, "sleep"), \
                patch.object(vm, "guest", return_value=subprocess.CompletedProcess([], 0, json.dumps(progress))):
            results, _, failure = vm.wait_for_fixtures(None, "review")
        self.assertEqual(results, [])
        self.assertEqual(failure, progress["error"])

    def test_status_observes_the_recorded_runner_before_completion_without_task_scheduler(self):
        command = vm.fixture_status_command("C:\\run")
        self.assertNotIn("ScheduledTask", command)
        self.assertLess(command.index("Get-Process -Id"), command.index("\\complete"))
        self.assertLess(command.index("\\runner.json"), command.index("\\complete"))

    def test_last_row_written_between_status_reads_is_kept(self):
        plan = {"runs": ["layers", "palettes"], "timeout_minutes": 20}
        rows = [{"name": name, "exit": 0, "seconds": 1} for name in plan["runs"]]
        runner = {"log": rows[:1], "complete": False, "polls": 0}
        def guest(machine, command, **kwargs):
            if "results.jsonl" not in command:
                return subprocess.CompletedProcess([], 0, "", "")
            runner["polls"] += 1
            reads = sorted(("complete", "log"), key=lambda key: command.index({"complete": "\\complete'", "log": "\\results.jsonl"}[key]))
            observed = {"plan": plan, "error": None, "runner": runner["polls"] == 1}
            for read in reads:
                observed[read] = runner[read]
                if runner["polls"] == 1:
                    runner.update(log=rows, complete=True)
            observed["log"] = "\n".join(map(json.dumps, observed["log"]))
            return subprocess.CompletedProcess([], 0, json.dumps(observed), "")
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", side_effect=guest):
            results, _, failure = vm.wait_for_fixtures(None, "review")
        self.assertIsNone(failure)
        self.assertEqual(results, rows)

    def test_unrecorded_runner_is_still_starting(self):
        snapshots = [{"plan": None, "log": None, "complete": False, "runner": None},
                     {"plan": {"runs": ["layers"], "timeout_minutes": 20}, "log": '{"name":"layers","exit":0,"seconds":1}',
                      "complete": True, "runner": True}]
        with patch.object(vm.time, "sleep"), \
                patch.object(vm, "guest", side_effect=lambda *args, **kwargs: subprocess.CompletedProcess([], 0, json.dumps(snapshots.pop(0)))):
            results, _, failure = vm.wait_for_fixtures(None, "review")
        self.assertIsNone(failure)
        self.assertEqual(len(results), 1)

    def slow_status(self, transport):
        plan = {"runs": ["layers"], "timeout_minutes": 20}
        statuses = [subprocess.TimeoutExpired("status", 60),
                    json.dumps({"plan": plan, "log": '{"name":"layers","exit":0,"seconds":1}', "complete": True, "runner": True})]
        calls = []
        def guest(machine, command, **kwargs):
            calls.append(command)
            if command == "exit 0":
                if transport is not None:
                    raise transport
                return subprocess.CompletedProcess([], 0, "", "")
            if "taskkill" in command:
                return subprocess.CompletedProcess([], 0, "", "")
            status = statuses.pop(0)
            if isinstance(status, Exception):
                raise status
            return subprocess.CompletedProcess([], 0, status, "")
        with TemporaryDirectory() as directory, patch.object(vm, "ARTIFACTS", Path(directory)), \
                patch.object(vm.time, "sleep"), patch.object(vm, "guest", side_effect=guest):
            results, _, failure = vm.wait_for_fixtures(SimpleNamespace(name="owner-r1"),
                                                       "C:\\capycanvas\\artifacts\\windows\\vm-fixtures\\20261112-164506")
            record = Path(directory) / "owner-r1" / "20261112-164506" / "slow-status.jsonl"
            slow = [json.loads(line) for line in record.read_text().splitlines()] if record.exists() else []
        return results, failure, slow, calls

    def test_slow_status_with_a_live_transport_keeps_the_runner(self):
        results, failure, slow, calls = self.slow_status(None)
        self.assertIsNone(failure)
        self.assertEqual([row["name"] for row in results], ["layers"])
        self.assertEqual(len(slow), 1)
        self.assertGreaterEqual(slow[0]["elapsed"], 0)
        self.assertIn("results.jsonl", slow[0]["command"])
        self.assertIn("exit 0", calls)
        self.assertFalse(any("taskkill" in command or "Stop-ScheduledTask" in command for command in calls))

    def test_slow_status_with_a_dead_transport_fails_the_runner(self):
        results, failure, slow, calls = self.slow_status(subprocess.TimeoutExpired("exit 0", 20))
        self.assertEqual(results, [])
        self.assertIn("owner-r1 stopped responding to SSH", failure)
        self.assertEqual(slow, [])
        self.assertTrue(any("taskkill" in command for command in calls))

    def test_failed_runner_is_drained_then_stopped_by_its_recorded_process(self):
        events = []
        def guest(machine, command, **kwargs):
            if "taskkill" in command:
                events.append("stop")
                self.assertIn("C:\\run\\runner.json", command)
                self.assertIn("WaitForExit", command)
                raise subprocess.CalledProcessError(1, "stop", output="", stderr="The fixture runner 412 survived its stop.")
            raise subprocess.CalledProcessError(1, "progress", output="", stderr="access denied")
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", side_effect=guest):
            _, _, failure = vm.wait_for_fixtures(None, "C:\\run", drain=lambda: events.append("drain"))
        self.assertEqual(events, ["drain", "stop"])
        self.assertIn("'access denied'", failure)
        self.assertIn("survived its stop", failure)

    def test_progress_transport_errors_preserve_remote_diagnostics(self):
        for stdout, stderr in (("", "ReadAllText sharing violation"), ("#< CLIXML", "guest error")):
            with self.subTest(stdout=stdout), patch.object(vm.time, "sleep"), \
                    patch.object(vm, "guest", return_value=subprocess.CompletedProcess([], 0, stdout, stderr)):
                _, _, failure = vm.wait_for_fixtures(None, "review")
            self.assertIn(repr(stdout), failure)
            self.assertIn(repr(stderr), failure)
        def denied(machine, command, **kwargs):
            if "taskkill" not in command:
                raise subprocess.CalledProcessError(1, "progress", output="partial stdout", stderr="access denied")
            return subprocess.CompletedProcess([], 0)
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", side_effect=denied):
            _, _, failure = vm.wait_for_fixtures(None, "review")
        self.assertIn("'partial stdout'", failure)
        self.assertIn("'access denied'", failure)

    def test_partial_jsonl_tail_does_not_stop_a_live_runner(self):
        plan = {"runs": ["layers", "palettes"], "timeout_minutes": 20}
        rows = [{"name": name, "exit": 0, "seconds": 1} for name in plan["runs"]]
        snapshots = [json.dumps({"plan": plan, "log": json.dumps(rows[0])+"\n"+json.dumps(rows[1])[:9], "complete": False, "runner": True}),
                     json.dumps({"plan": plan, "log": "\n".join(map(json.dumps, rows)), "complete": True, "runner": True})]
        calls = []
        def guest(machine, command, **kwargs):
            calls.append(command)
            return subprocess.CompletedProcess([], 0, snapshots.pop(0), "")
        with patch.object(vm.time, "sleep"), patch.object(vm, "guest", side_effect=guest):
            results, actual, failure = vm.wait_for_fixtures(None, "review")
        self.assertEqual(results, rows)
        self.assertEqual(actual, plan)
        self.assertIsNone(failure)
        self.assertFalse(any("taskkill" in command for command in calls))


class FixtureDumpsBoundaryTests(unittest.TestCase):
    def exercise(self, mode, restore_fails=False):
        with TemporaryDirectory() as directory:
            local = Path(directory)
            (local / 'complete').write_text('raw guest marker')
            raw = '{"name":"notice","exit":7,"seconds":1,"message":"Original assertion"}\n'
            (local / 'results.jsonl').write_text(raw)
            events = []
            scripts = []
            machine = SimpleNamespace(name='owned-runner')
            def admin(machine, script):
                scripts.append(script)
                self.assertIn('Language.Parser]::ParseFile', script)
                self.assertIn('run-fixtures.ps1', script)
                if 'Enable-FixtureLocalDumps (Get-FixtureLocalDumps)' in script:
                    events.append('admin-arm')
                    if mode == 'partial-arm':
                        raise SystemExit('Original partial arm failure')
                else:
                    events.append('admin-restore')
                    self.assertIn('Import-Clixml -LiteralPath $backup', script)
                    self.assertIn('wer/registry-before.clixml', script)
                    if restore_fails:
                        raise RuntimeError('Exact restoration failed')
            def desktop(*args):
                events.append('limited-desktop')
                if mode == 'desktop-error':
                    raise RuntimeError('Original desktop error')
            def wait(*args):
                events.append('wait')
                if mode == 'wait-error':
                    raise RuntimeError('Original wait error')
                return ([{'name':'notice','exit':7}], {'runs':['notice']}, 'Original fixture error' if mode == 'fixture-error' else None)
            def retrieve(*args):
                events.append('retrieve')
                self.assertEqual(events[-2], 'admin-restore')
                return local
            with patch.object(vm, 'guest_script', side_effect=admin), patch.object(vm, 'desktop', side_effect=desktop), \
                    patch.object(vm, 'wait_for_fixtures', side_effect=wait), patch.object(vm, 'retrieve', side_effect=retrieve), patch('builtins.print'):
                result = vm.execute_fixtures(machine, SimpleNamespace(timeout_minutes=20, profile='release'),
                                             r'C:\owned\runtime', {'hardware_gpu':False}, ['notice'])
            expected = ['admin-arm']
            if mode != 'partial-arm':
                expected.append('limited-desktop')
                if mode != 'desktop-error':
                    expected.append('wait')
            expected += ['admin-restore', 'retrieve']
            self.assertEqual(events, expected)
            self.assertEqual((local / 'complete').read_text(), 'raw guest marker')
            self.assertEqual((local / 'results.jsonl').read_text(), raw)
            if mode in ('partial-arm', 'desktop-error', 'wait-error', 'fixture-error'):
                self.assertIn('Original', result['failure'])
            if restore_fails:
                self.assertFalse(result['complete'])
                self.assertIn('WER restoration failed', result['failure'])
                self.assertIn('Exact restoration failed', (local / 'wer/restore-error.txt').read_text())
            else:
                self.assertEqual(result['complete'], mode == 'normal')
            if mode in ('normal', 'fixture-error'):
                self.assertEqual(result['results'], [{'name':'notice','exit':7}])
            self.assertEqual(len(scripts), 2)
    def test_admin_restores_before_retrieval(self):
        self.exercise('normal')
    def test_original_fixture_error_and_results_survive(self):
        self.exercise('fixture-error')
    def test_desktop_exception_restores(self):
        self.exercise('desktop-error')
    def test_wait_exception_restores(self):
        self.exercise('wait-error')
    def test_partial_arm_never_starts_limited_task(self):
        self.exercise('partial-arm')
    def test_restore_fault_cannot_report_complete(self):
        self.exercise('normal', restore_fails=True)
    def test_simultaneous_fault_preserves_original(self):
        self.exercise('fixture-error', restore_fails=True)
    def test_partial_arm_and_restore_fault_preserve_original(self):
        self.exercise('partial-arm', restore_fails=True)


if __name__ == "__main__":
    unittest.main()
