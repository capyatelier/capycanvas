#!/usr/bin/env python3
"""Pick, lock and pin one of the machine's NVIDIA GPUs for a test or bench.

  gpu-pick list
  gpu-pick pick bench|test [--gpu auto|INDEX|PCI]
  gpu-pick run bench|test [--gpu auto|INDEX|PCI] [--timeout SECONDS] -- COMMAND...

A bench holds the GPU's lock exclusively and never lands on the display GPU unless
named; a test holds it shared and uses the display GPU only when CAPY_GPU_ALLOW_DISPLAY=1 and no other GPU
can take it. INDEX is the LAYER_GPU_INDEX (Vulkan) index. `run` waits for the
lock, exports CAPY_BENCH_GPU (the PCI address that workspace-motion.sh pins its
private Mutter to) and, for tests, DRI_PRIME, which lists the GPU first for every
Vulkan program, and LAYER_GPU_INDEX=0, then execs COMMAND holding the lock.
Work that does not pin keeps the global GPU lock.
"""
import argparse
import ctypes
import fcntl
import functools
import os
from pathlib import Path
import re
import subprocess
import sys
import time

LOCK_DIR = Path("/mnt/localssd")
LOCKED = "CAPY_GPU_LOCKED"
GPU_SELECTION_TAGS = ("mutter-device-ignore", "mutter-device-preferred-primary")
POLL_SECONDS = 2


class Gpu:
    def __init__(self, bus, name, utilization, memory, index, display):
        self.bus, self.name, self.utilization, self.memory, self.index, self.display = bus, name, utilization, memory, index, display
        self.lock = LOCK_DIR / f"capy-gpu-{bus}.lock"
        self.queue = LOCK_DIR / f"capy-gpu-{bus}.queue"

    def holders(self):
        try:
            status = self.lock.stat()
        except FileNotFoundError:
            return 0
        wanted = (os.major(status.st_dev), os.minor(status.st_dev), status.st_ino)
        count = 0
        for line in Path("/proc/locks").read_text().splitlines():
            fields = line.split()
            if len(fields) > 5 and fields[1] == "FLOCK":
                major, minor, inode = fields[5].split(":")
                count += (int(major, 16), int(minor, 16), int(inode)) == wanted
        return count

    def load(self):
        return (self.holders(), self.utilization, self.memory)


def short_bus(text):
    match = re.fullmatch(r"(?:[0-9a-f]{4,8}:)?([0-9a-f]{2}:[0-9a-f]{2})(?:\.([0-7]))?", text.strip().lower())
    if not match:
        raise SystemExit(f"{text!r} is not a PCI address")
    return f"{match.group(1)}.{match.group(2) or '0'}"


class ApplicationInfo(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint32), ("next", ctypes.c_void_p), ("name", ctypes.c_char_p),
                ("version", ctypes.c_uint32), ("engine", ctypes.c_char_p), ("engine_version", ctypes.c_uint32),
                ("api_version", ctypes.c_uint32)]


class InstanceInfo(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint32), ("next", ctypes.c_void_p), ("flags", ctypes.c_uint32),
                ("application", ctypes.POINTER(ApplicationInfo)), ("layers", ctypes.c_uint32),
                ("layer_names", ctypes.c_void_p), ("extensions", ctypes.c_uint32),
                ("extension_names", ctypes.c_void_p)]


class IdProperties(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint32), ("next", ctypes.c_void_p), ("device", ctypes.c_ubyte * 16),
                ("driver", ctypes.c_ubyte * 16), ("luid", ctypes.c_ubyte * 8), ("mask", ctypes.c_uint32),
                ("luid_valid", ctypes.c_uint32)]


class Properties(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint32), ("next", ctypes.c_void_p), ("properties", ctypes.c_ubyte * 1024)]


@functools.cache
def vulkan_uuids():
    display = {name: os.environ.pop(name) for name in ("DISPLAY", "WAYLAND_DISPLAY", "DRI_PRIME") if name in os.environ}
    try:
        return enumerate_vulkan()
    finally:
        os.environ.update(display)


def enumerate_vulkan():
    vulkan = ctypes.CDLL("libvulkan.so.1")
    application = ApplicationInfo(0, None, None, 0, None, 0, (1 << 22) | (1 << 12))
    info = InstanceInfo(1, None, 0, ctypes.pointer(application), 0, None, 0, None)
    instance = ctypes.c_void_p()
    if vulkan.vkCreateInstance(ctypes.byref(info), None, ctypes.byref(instance)):
        raise SystemExit("Vulkan instance creation failed")
    count = ctypes.c_uint32()
    vulkan.vkEnumeratePhysicalDevices(instance, ctypes.byref(count), None)
    devices = (ctypes.c_void_p * count.value)()
    vulkan.vkEnumeratePhysicalDevices(instance, ctypes.byref(count), devices)
    uuids = []
    for device in devices:
        identity = IdProperties(1000071004)
        properties = Properties(1000059001, ctypes.cast(ctypes.pointer(identity), ctypes.c_void_p))
        vulkan.vkGetPhysicalDeviceProperties2(ctypes.c_void_p(device), ctypes.byref(properties))
        raw = bytes(identity.device).hex()
        uuids.append(f"GPU-{raw[:8]}-{raw[8:12]}-{raw[12:16]}-{raw[16:20]}-{raw[20:]}")
    vulkan.vkDestroyInstance(instance, None)
    return uuids


def gpus():
    rows = subprocess.run(
        ["nvidia-smi", "--query-gpu=pci.bus_id,gpu_uuid,name,utilization.gpu,memory.used", "--format=csv,noheader,nounits"],
        check=True, capture_output=True, text=True).stdout.splitlines()
    order = vulkan_uuids()
    found = []
    for row in rows:
        bus, uuid, name, utilization, memory = (field.strip() for field in row.split(","))
        if uuid not in order:
            continue
        bus = short_bus(bus)
        display = Path(f"/sys/bus/pci/devices/0000:{bus}/boot_vga").read_text().strip() == "1"
        found.append(Gpu(bus, name, int(utilization), int(memory), order.index(uuid), display))
    return sorted(found, key=lambda gpu: gpu.bus)


def first_in_vulkan(gpu):
    return {"DRI_PRIME": f"pci-0000_{re.sub(r'[:.]', '_', gpu.bus)}", "LAYER_GPU_INDEX": "0"}


def named(spec, available):
    if spec.isdigit():
        matches = [gpu for gpu in available if gpu.index == int(spec)]
    else:
        matches = [gpu for gpu in available if gpu.bus == short_bus(spec)]
    if not matches:
        raise SystemExit(f"No GPU matches {spec!r}")
    return matches[0]


def preference(kind, available):
    quiet = sorted((gpu for gpu in available if not gpu.display), key=Gpu.load)
    display_ok = kind == "test" and os.environ.get("CAPY_GPU_ALLOW_DISPLAY") == "1"
    return quiet + [gpu for gpu in available if gpu.display] if display_ok else quiet


def flock_now(path, mode):
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT, 0o666)
    try:
        fcntl.flock(descriptor, mode | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(descriptor)
        return None
    return descriptor


def try_lock(gpu, kind):
    if kind == "test":
        queue = flock_now(gpu.queue, fcntl.LOCK_SH)
        if queue is None:
            return None
        os.close(queue)
    return flock_now(gpu.lock, fcntl.LOCK_EX if kind == "bench" else fcntl.LOCK_SH)


def candidates(kind, spec, available):
    found = [named(spec, available)] if spec != "auto" else preference(kind, available)
    if not found:
        hint = "; tests may use the display GPU with CAPY_GPU_ALLOW_DISPLAY=1" if kind == "test" else ""
        raise SystemExit(f"No GPU here can take a {kind}{hint}")
    return found


def attempt(kind, spec, available):
    for gpu in candidates(kind, spec, available):
        descriptor = try_lock(gpu, kind)
        if descriptor is not None:
            return gpu, descriptor
    return None


def pick(kind, spec):
    available = gpus()
    held = attempt(kind, spec, available)
    if held is None:
        return candidates(kind, spec, available)[0]
    os.close(held[1])
    return held[0]


def claim(kind, spec, timeout):
    deadline = None if timeout is None else time.monotonic() + timeout
    available = gpus()
    queued = None
    try:
        while (held := attempt(kind, spec, available)) is None:
            if kind == "bench" and queued is None:
                queued = flock_now(candidates(kind, spec, available)[0].queue, fcntl.LOCK_EX)
            if deadline is not None and time.monotonic() > deadline:
                raise SystemExit(f"Timed out waiting for a {kind} GPU lock")
            time.sleep(POLL_SECONDS)
            available = gpus() if spec == "auto" else available
        return held
    finally:
        if queued is not None:
            os.close(queued)


class GpuLock:
    def __init__(self, gpu, kind, timeout=None):
        self.gpu, self.kind, self.timeout, self.descriptor = gpu, kind, timeout, None

    def __enter__(self):
        if os.environ.get(LOCKED) != self.gpu.bus:
            self.descriptor = claim(self.kind, self.gpu.bus, self.timeout)[1]
        return self

    def __exit__(self, *exc):
        if self.descriptor is not None:
            os.close(self.descriptor)


def udev_overlay(spec, directory):
    available = gpus()
    chosen = named(spec, available)
    Path(directory).mkdir(parents=True, exist_ok=True)
    arguments = []
    for gpu in available:
        for kind in ("render", "card"):
            device = os.stat(f"/dev/dri/by-path/pci-0000:{gpu.bus}-{kind}").st_rdev
            source = Path(f"/run/udev/data/c{os.major(device)}:{os.minor(device)}")
            kept = [line for line in source.read_text().splitlines()
                    if line[2:] not in GPU_SELECTION_TAGS]
            tag = GPU_SELECTION_TAGS[1] if gpu is chosen else GPU_SELECTION_TAGS[0]
            replacement = Path(directory) / source.name
            replacement.write_text("\n".join([*kept, f"G:{tag}", f"Q:{tag}"]) + "\n")
            arguments += ["--ro-bind", str(replacement), str(source)]
    return arguments


def main(argv):
    split = argv.index("--") if "--" in argv else len(argv)
    argv, program = argv[:split], argv[split + 1:]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    for name in ("pick", "run"):
        command = commands.add_parser(name)
        command.add_argument("kind", choices=("bench", "test"))
        command.add_argument("--gpu", default="auto")
        if name == "run":
            command.add_argument("--timeout", type=float)
    resolve = commands.add_parser("resolve")
    resolve.add_argument("gpu")
    overlay = commands.add_parser("bwrap-args")
    overlay.add_argument("gpu")
    overlay.add_argument("directory")
    args = parser.parse_args(argv)
    if args.command == "list":
        for gpu in gpus():
            print(f"{gpu.index}\t{gpu.bus}\t{'display' if gpu.display else '-'}\t{gpu.holders()} holders\t{gpu.lock}")
    elif args.command == "pick":
        gpu = pick(args.kind, args.gpu)
        print(gpu.index, gpu.bus, gpu.lock)
    elif args.command == "resolve":
        gpu = pick("bench", args.gpu)
        print(gpu.bus)
    elif args.command == "bwrap-args":
        print("\n".join(udev_overlay(args.gpu, args.directory)))
    else:
        if not program:
            parser.error("run needs a command after --")
        gpu, descriptor = claim(args.kind, args.gpu, args.timeout)
        os.set_inheritable(descriptor, True)
        environment = dict(os.environ, CAPY_BENCH_GPU=gpu.bus, **{LOCKED: gpu.bus})
        if args.kind == "test":
            environment.update(first_in_vulkan(gpu))
        print(f"gpu-pick: {args.kind} on {gpu.bus}", file=sys.stderr, flush=True)
        os.execvpe(program[0], program, environment)


if __name__ == "__main__":
    main(sys.argv[1:])
