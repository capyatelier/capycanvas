import os
from pathlib import Path
import subprocess


def mac_app_icon_entries():
    return [
        {"idiom": "mac", "size": f"{size}x{size}", "scale": f"{scale}x",
         "filename": f"AppIcon-Mac-{size}@{scale}x.png"}
        for size in (16, 32, 128, 256, 512) for scale in (1, 2)
    ]


def write_mac_app_icon(source, destination):
    destination.mkdir(parents=True, exist_ok=True)
    entries = mac_app_icon_entries()
    arguments = []
    for entry in entries:
        size = int(entry["size"].split("x")[0]) * int(entry["scale"][0])
        arguments.extend([str(destination / entry["filename"]), str(size)])
    environment = {key: value for key, value in os.environ.items() if key != "SDKROOT"}
    subprocess.run(["xcrun", "--sdk", "macosx", "swift", str(Path(__file__).with_name("mac-app-icon.swift")),
                    str(source), *arguments], check=True, env=environment)
    return {"images": entries, "info": {"version": 1, "author": "xcode"}}
