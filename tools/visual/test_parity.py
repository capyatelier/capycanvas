import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from PIL import Image, ImageDraw

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import parity
import parity_a11y


def make_synthetic_frame(width, height, theme, state, host):
    dark = theme == "dark"
    bg = (51, 51, 51) if dark else (184, 184, 184)
    panel_bg = (65, 65, 65) if dark else (237, 237, 237)
    strip_bg = (46, 46, 46) if dark else (210, 210, 210)
    ctrl_bg = (54, 54, 54) if dark else (250, 250, 250)
    accent = (53, 132, 228)
    ink = (250, 250, 251) if dark else (46, 46, 50)
    popup_bg = (65, 65, 65) if (dark and host == "gtk") else ((36, 38, 43) if dark else ((237, 237, 237) if host == "gtk" else (247, 247, 250)))
    entry_bg = (51, 51, 51) if (dark and host == "gtk") else ((23, 25, 31) if dark else (255, 255, 255))

    if state == "hovered":
        delta = 18 if dark else -18
        ctrl_bg = tuple(max(0, min(255, c + delta)) for c in ctrl_bg)
    elif state == "pressed":
        delta = 34 if dark else -36
        if host == "gpu":
            delta = 26 if dark else -24
        ctrl_bg = tuple(max(0, min(255, c + delta)) for c in ctrl_bg)

    img = Image.new("RGB", (width, height), bg)
    draw = ImageDraw.Draw(img)

    px = 1030
    py = 420
    pw = 242
    ph = 365
    draw.rectangle([px, py, px + pw - 1, py + ph - 1], fill=panel_bg)
    draw.rectangle([px, py, px + pw - 1, py + 35], fill=strip_bg)
    draw.rectangle([px + 8, py + 8, px + 70, py + 26], fill=panel_bg)
    draw.line([(px + 18, py + 17), (px + 54, py + 17)], fill=ink, width=2)

    blend_x = px + 6 if host == "gtk" else px + 5
    blend_y = py + 42 if host == "gtk" else py + 44
    blend_w = 112 if host == "gtk" else 113
    draw.rectangle([blend_x, blend_y, blend_x + blend_w - 1, blend_y + 25], fill=ctrl_bg)
    draw.line([(blend_x + 10, blend_y + 13), (blend_x + 56, blend_y + 13)], fill=ink, width=2)

    row_y = py + 104
    row_h = 36 if host == "gtk" else 44
    draw.rectangle([px + 5, row_y, px + pw - 6, row_y + row_h - 1], fill=accent)
    draw.line([(px + 96, row_y + 18), (px + 150, row_y + 18)], fill=ink, width=2)

    if state == "blend-menu-open":
        mx, my, mw, mh = blend_x, blend_y + 28, 180, 120
        draw.rectangle([mx, my, mx + mw - 1, my + mh - 1], fill=popup_bg, outline=accent)
        draw.line([(mx + 12, my + 16), (mx + 90, my + 16)], fill=ink, width=2)
    elif state == "rename-editor":
        ex, ey, ew, eh = px + 92, row_y + 6, 120, 24
        draw.rectangle([ex, ey, ex + ew - 1, ey + eh - 1], fill=entry_bg, outline=accent)
        draw.line([(ex + 8, ey + 12), (ex + 64, ey + 12)], fill=ink, width=2)

    return img


def make_synthetic_a11y(host, state):
    px, py, pw, ph = 1030, 420, 242, 365
    blend_x = px + 6 if host == "gtk" else px + 5
    blend_y = py + 42 if host == "gtk" else py + 44
    blend_w = 112 if host == "gtk" else 113
    row_h = 36 if host == "gtk" else 44
    base_states = ["visible", "showing", "sensitive", "focusable"]

    nodes = [
        {
            "path": [0],
            "role": "frame" if host == "gtk" else "window",
            "name": "Capy Canvas",
            "id": "",
            "states": ["visible", "showing"],
            "window_bounds": [0, 0, 1280, 800],
            "actions": [],
        },
        {
            "path": [0, 1],
            "role": "panel",
            "name": "Layers" if host == "gpu" else "",
            "id": "workspace-group-16" if host == "gpu" else "",
            "states": ["visible", "showing"],
            "window_bounds": [px, py, pw, ph],
            "actions": [],
        },
        {
            "path": [0, 1, 0],
            "role": "label" if host == "gtk" else "page tab",
            "name": "Layers",
            "id": "" if host == "gtk" else "panel-tab-layers",
            "states": ["visible", "showing"],
            "window_bounds": [px + 12, py + 8, 52, 18],
            "text": "Layers",
            "text_bounds": [px + 14, py + 10, 46, 15],
            "actions": [],
        },
        {
            "path": [0, 1, 1],
            "role": "toggle button" if host == "gtk" else "push button",
            "name": "Layer blend mode" if host == "gtk" else "Blend mode",
            "id": "" if host == "gtk" else "layer-blend",
            "states": base_states + (["has-popup"] if host == "gtk" else []),
            "window_bounds": [blend_x, blend_y, blend_w, 26],
            "actions": ["click"],
        },
        {
            "path": [0, 1, 2],
            "role": "label",
            "name": "Normal",
            "id": "",
            "states": ["visible", "showing"],
            "window_bounds": [blend_x + 8, blend_y + 4, 72, 18],
            "text": "Normal",
            "text_bounds": [blend_x + 8, blend_y + 5, 68, 16],
            "actions": [],
        },
        {
            "path": [0, 1, 3],
            "role": "list item",
            "name": "" if host == "gtk" else "Layer 2 layer row",
            "id": "" if host == "gtk" else "layer-row-2",
            "states": base_states + ["selected"],
            "window_bounds": [px + 5, py + 104, pw - 10, row_h],
            "actions": ["click"],
        },
        {
            "path": [0, 1, 3, 0],
            "role": "label" if host == "gtk" else "push button",
            "name": "Layer 2",
            "id": "" if host == "gtk" else "layer-2-name",
            "states": ["visible", "showing"],
            "window_bounds": [px + 94, py + 112, 110, 18],
            "text": "Layer 2",
            "text_bounds": [px + 94, py + 113, 62, 16],
            "actions": ["click"] if host == "gpu" else [],
        },
        {
            "path": [0, 1, 4],
            "role": "push button",
            "name": "New layer",
            "id": "" if host == "gtk" else "layer-new",
            "states": base_states,
            "window_bounds": [px + 6, py + ph - 32, 26, 26],
            "actions": ["click"],
        },
    ]

    if host == "gtk":
        nodes.append(
            {
                "path": [0, 1, 5],
                "role": "push button",
                "name": "Layer actions",
                "id": "",
                "states": base_states,
                "window_bounds": [px + 206, py + ph - 32, 26, 26],
                "actions": ["click"],
            }
        )
    else:
        nodes.append(
            {
                "path": [0, 1, 6],
                "role": "push button",
                "name": "GPU diagnostic button",
                "id": "gpu-extra",
                "states": base_states,
                "window_bounds": [px + 180, py + ph - 32, 24, 24],
                "actions": ["click"],
            }
        )

    if state == "blend-menu-open":
        nodes.append(
            {
                "path": [0, 2],
                "role": "menu",
                "name": "Blend modes",
                "id": "popup-menu" if host == "gpu" else "",
                "states": ["visible", "showing", "expanded"],
                "window_bounds": [blend_x, blend_y + 28, 180, 120],
                "actions": [],
            }
        )
        nodes.append(
            {
                "path": [0, 2, 0],
                "role": "menu item",
                "name": "Multiply",
                "id": "",
                "states": base_states,
                "window_bounds": [blend_x + 4, blend_y + 56, 172, 26],
                "actions": ["click"],
            }
        )

    if state == "rename-editor":
        nodes.append(
            {
                "path": [0, 1, 3, 1],
                "role": "entry" if host == "gtk" else "text",
                "name": "Rename layer",
                "id": "" if host == "gtk" else "layer-rename",
                "states": base_states + ["focused", "editable"],
                "window_bounds": [px + 92, py + 110, 120, 24],
                "text": "Layer 2",
                "text_bounds": [px + 96, py + 114, 58, 16],
                "actions": [],
            }
        )

    return {"pid": 1000 if host == "gtk" else 2000, "found": True, "node_count": len(nodes), "truncated": False, "nodes": nodes}


class StateAndConfigTests(unittest.TestCase):
    def test_default_states_cover_chunk1_acceptance_slice(self):
        resolved = parity.resolve_states(parity.DEFAULT_STATES)
        names = [spec.name for spec in resolved]
        self.assertEqual(names, ["default", "hovered", "pressed", "blend-menu-open", "rename-editor"])
        for spec in resolved:
            self.assertRegex(spec.name, parity.STATE_SLUG_RE)
            self.assertEqual(spec.panel, "Layers")

    def test_unknown_or_invalid_states_are_rejected(self):
        with self.assertRaises(ValueError):
            parity.resolve_states("default,nonexistent-state")
        with self.assertRaises(ValueError):
            parity.resolve_states("Invalid_Slug")
        with self.assertRaises(ValueError):
            parity.resolve_states("")

    def test_size_scale_and_output_validation(self):
        self.assertEqual(parity.parse_size("1280x800"), (1280, 800))
        with self.assertRaises(ValueError):
            parity.parse_size("100x100")
        with self.assertRaises(ValueError):
            parity.parse_size("wide")
        self.assertEqual(parity.validate_scale(2), 2)
        with self.assertRaises(ValueError):
            parity.validate_scale(5)
        with self.assertRaises(ValueError):
            parity.validate_output_dir(Path("/tmp/parity-scratch"), live_capture=True)
        self.assertEqual(
            parity.validate_output_dir(Path("/tmp/parity-scratch"), live_capture=False),
            Path("/tmp/parity-scratch").resolve(),
        )

    def test_isolated_environment_and_matched_configs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            session = root / "session"
            ini_path, fc_path = parity.prepare_session_files(session, "dark")
            ini = ini_path.read_text()
            self.assertIn("gtk-theme-name=Adwaita", ini)
            self.assertIn("gtk-application-prefer-dark-theme=1", ini)
            self.assertIn("gtk-font-name=Adwaita Sans 11", ini)
            self.assertIn("gtk-enable-animations=0", ini)
            fc = fc_path.read_text()
            self.assertIn("<family>Adwaita Sans</family>", fc)
            self.assertIn("<const>hintslight</const>", fc)

            dirty_env = {
                "PATH": "/usr/bin:/bin",
                "DISPLAY": ":0",
                "WAYLAND_DISPLAY": "wayland-0",
                "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/1000/bus",
                "AT_SPI_BUS_ADDRESS": "unix:path=/tmp/atspi",
                "CAPY_STORAGE_DIR": "/home/user/.config",
                "XDG_CONFIG_HOME": "/home/user/.config",
                "GTK_THEME": "Custom",
            }
            env = parity.build_isolated_env(
                host="gpu",
                theme="dark",
                width=1280,
                height=800,
                scale=2,
                states=parity.resolve_states("default,blend-menu-open"),
                fixture=None,
                capture_dir=root / "gpu" / "dark",
                session_dir=session,
                executable=root / "parity_capture",
                base_env=dirty_env,
            )
            self.assertNotIn("DISPLAY", env)
            self.assertNotIn("WAYLAND_DISPLAY", env)
            self.assertNotIn("DBUS_SESSION_BUS_ADDRESS", env)
            self.assertNotIn("AT_SPI_BUS_ADDRESS", env)
            self.assertNotIn("GTK_THEME", env)
            self.assertEqual(env["LAYER_MOTION_VIEWPORT"], "2560x1600")
            self.assertEqual(env["LAYER_MOTION_SCALE"], "2")
            self.assertEqual(env["FONTCONFIG_FILE"], str(fc_path))
            self.assertEqual(env["XDG_CONFIG_HOME"], str(session / "config"))
            self.assertEqual(env["GTK_A11Y"], "atspi")
            self.assertEqual(env["CAPY_PARITY_STATES"], "default,blend-menu-open")

    def test_extract_cargo_test_executable(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "parity_capture-1234"
            exe.write_bytes(b"")
            messages = "\n".join(
                [
                    json.dumps({"reason": "compiler-artifact", "profile": {"test": False}, "target": {"name": "layer-linux"}, "executable": str(exe)}),
                    json.dumps({"reason": "compiler-artifact", "profile": {"test": True}, "target": {"name": "parity_capture"}, "executable": str(exe)}),
                ]
            )
            self.assertEqual(parity.extract_cargo_test_executable(messages), exe.resolve())


class A11yAndMetricTests(unittest.TestCase):
    def test_a11y_selectors_locate_chunk1_targets_on_both_hosts(self):
        for host in ("gtk", "gpu"):
            nodes_default = make_synthetic_a11y(host, "default")["nodes"]
            self.assertTrue(parity_a11y.select_node(nodes_default, "frame")["found"])
            self.assertTrue(parity_a11y.select_node(nodes_default, "layers-panel")["found"])
            blend = parity_a11y.select_node(nodes_default, "layer-blend")
            self.assertTrue(blend["found"])
            self.assertEqual(blend["bounds"][3], 26.0)
            self.assertTrue(parity_a11y.select_node(nodes_default, "new-layer")["found"])
            self.assertTrue(parity_a11y.select_node(nodes_default, "active-layer-row")["found"])
            name_node = parity_a11y.select_node(nodes_default, "active-layer-name")
            self.assertTrue(name_node["found"])
            self.assertEqual(name_node["name"], "Layer 2")

            nodes_menu = make_synthetic_a11y(host, "blend-menu-open")["nodes"]
            self.assertTrue(parity_a11y.select_node(nodes_menu, "blend-menu")["found"])

            nodes_rename = make_synthetic_a11y(host, "rename-editor")["nodes"]
            rename = parity_a11y.select_node(nodes_rename, "rename-entry")
            self.assertTrue(rename["found"])
            self.assertEqual(rename["bounds"], [1122.0, 530.0, 120.0, 24.0])

    def test_a11y_matching_deltas_missing_and_extra_nodes(self):
        gtk_a11y = make_synthetic_a11y("gtk", "default")
        gpu_a11y = make_synthetic_a11y("gpu", "default")
        panel_rect = [1030.0, 420.0, 242.0, 365.0]
        report = parity.match_a11y_nodes(gtk_a11y, gpu_a11y, panel_rect, panel_rect)

        matched_by_name = {row["name"]: row for row in report["matched"]}
        self.assertIn("Layer blend mode", matched_by_name)
        blend_row = matched_by_name["Layer blend mode"]
        self.assertEqual(blend_row["match_kind"], "id")
        self.assertEqual(blend_row["delta"]["dx"], -1.0)
        self.assertEqual(blend_row["delta"]["dy"], 2.0)
        self.assertEqual(blend_row["delta"]["dw"], 1.0)
        self.assertEqual(blend_row["delta"]["dh"], 0.0)
        self.assertTrue(blend_row["in_layers"])

        missing_names = {row["name"] for row in report["missing_on_gpu"]}
        extra_names = {row["name"] for row in report["extra_on_gpu"]}
        self.assertIn("Layer actions", missing_names)
        self.assertIn("GPU diagnostic button", extra_names)
        self.assertEqual(report["layers_scope"]["missing_on_gpu_count"], 1)

    def test_text_extents_and_color_roles_and_hover_shift(self):
        gtk_default = make_synthetic_frame(1280, 800, "light", "default", "gtk")
        gpu_default = make_synthetic_frame(1280, 800, "light", "default", "gpu")
        gtk_pressed = make_synthetic_frame(1280, 800, "light", "pressed", "gtk")
        gpu_pressed = make_synthetic_frame(1280, 800, "light", "pressed", "gpu")
        gtk_a11y = make_synthetic_a11y("gtk", "pressed")
        gpu_a11y = make_synthetic_a11y("gpu", "pressed")

        panel_rect = [1030.0, 420.0, 242.0, 365.0]
        text_matches = parity.match_text_extents(gtk_a11y, gpu_a11y, None, None, panel_rect, panel_rect)
        texts = {row["text"]: row for row in text_matches}
        self.assertIn("Normal", texts)
        self.assertEqual(texts["Normal"]["gtk_source"], "a11y_text_bounds")
        self.assertEqual(texts["Normal"]["delta"]["dx"], -1.0)

        roles = parity.sample_role_colors(
            gtk_pressed,
            gpu_pressed,
            "light",
            parity.STATE_SPECS["pressed"],
            1.0,
            panel_rect,
            panel_rect,
            [1036.0, 462.0, 112.0, 26.0],
            [1035.0, 464.0, 113.0, 26.0],
            gtk_a11y,
            gpu_a11y,
            text_matches,
            baseline_gtk_img=gtk_default,
            baseline_gpu_img=gpu_default,
        )
        self.assertEqual(roles["layers_surface"]["delta_rgb"], [0, 0, 0])
        self.assertEqual(roles["layers_surface"]["delta_e"], 0.0)
        self.assertEqual(roles["accent"]["gtk"]["hex"], "#3584E4")
        self.assertEqual(roles["accent"]["gpu"]["hex"], "#3584E4")
        self.assertEqual(roles["text_ink"]["gtk"]["hex"], "#2E2E32")
        shift = roles["state_overlay_shift"]
        self.assertEqual(shift["gtk_shift"]["delta_rgb"], [-36, -36, -36])
        self.assertEqual(shift["gpu_shift"]["delta_rgb"], [-24, -24, -24])
        self.assertEqual(shift["shift_delta_rgb"], [12, 12, 12])

    def test_multi_occurrence_text_extents_prefer_same_panel_match(self):
        gtk_a11y = make_synthetic_a11y("gtk", "default")
        gpu_a11y = make_synthetic_a11y("gpu", "default")
        gtk_a11y["nodes"].insert(
            0,
            {
                "path": [0, 0, 1],
                "role": "label",
                "name": "Normal",
                "states": ["visible", "showing"],
                "window_bounds": [1040, 220, 80, 20],
                "text": "Normal",
                "text_bounds": [1040, 220, 68, 16],
            },
        )
        gpu_a11y["nodes"].insert(
            0,
            {
                "path": [0, 0, 1],
                "role": "label",
                "name": "Normal",
                "states": ["visible", "showing"],
                "window_bounds": [1042, 222, 82, 20],
                "text": "Normal",
                "text_bounds": [1042, 222, 68, 16],
            },
        )
        panel_rect = [1030.0, 420.0, 242.0, 365.0]
        matches = parity.match_text_extents(gtk_a11y, gpu_a11y, None, None, panel_rect, panel_rect)
        normal = next(row for row in matches if row["text"] == "Normal")
        self.assertTrue(normal["in_layers"])
        self.assertGreaterEqual(normal["gtk_bounds"][1], 420.0)
        self.assertGreaterEqual(normal["gpu_bounds"][1], 420.0)

    def test_cursor_extraction_and_comparison(self):
        self.assertEqual(parity.extract_cursor({"cursor": "Pointer"}), "pointer")
        self.assertEqual(parity.extract_cursor({"cursor": None}, {"picked_ancestry": [{"cursor": None}, {"cursor": "text"}]}), "text")
        self.assertEqual(parity.extract_cursor({"cursor": "none (per-control; capture excludes compositor cursor)"}), "unknown")
        self.assertEqual(parity.compare_cursors("pointer", "pointer"), {"gtk": "pointer", "gpu": "pointer", "matched": True})
        self.assertEqual(parity.compare_cursors("text", "default"), {"gtk": "text", "gpu": "default", "matched": False})
        self.assertEqual(parity.compare_cursors("default", "unknown"), {"gtk": "default", "gpu": "unknown", "matched": None})

    def test_pair_sheet_handles_equal_and_mismatched_dimensions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            a = Image.new("RGB", (40, 20), (10, 20, 30))
            b = Image.new("RGB", (40, 20), (10, 25, 30))
            pair_path = root / "equal.png"
            diff_path = root / "equal-diff.png"
            self.assertTrue(parity.save_pair_sheet(a, b, pair_path, diff_path, label="test"))
            self.assertTrue(diff_path.is_file())
            with Image.open(pair_path) as sheet:
                self.assertEqual(sheet.size, (120, 52))

            c = Image.new("RGB", (30, 24), (10, 20, 30))
            mismatch_path = root / "mismatch.png"
            self.assertFalse(parity.save_pair_sheet(a, c, mismatch_path, root / "unused-diff.png"))
            with Image.open(mismatch_path) as sheet:
                self.assertEqual(sheet.size, (70, 56))


class EndToEndOfflineCliTests(unittest.TestCase):
    def test_compare_only_generates_pairs_crops_and_reports_for_chunk1_states(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for host in ("gtk", "gpu"):
                for theme in ("light", "dark"):
                    out_dir = root / host / theme
                    out_dir.mkdir(parents=True)
                    for state in parity.DEFAULT_STATES:
                        img = make_synthetic_frame(1280, 800, theme, state, host)
                        img.save(out_dir / f"{state}.png")
                        a11y = make_synthetic_a11y(host, state)
                        (out_dir / f"{state}.a11y.json").write_text(json.dumps(a11y))
                        cursor = "text" if (host == "gtk" and state == "rename-editor") else ("default" if host == "gtk" else "unknown")
                        meta = {
                            "state": state,
                            "host": host,
                            "theme": theme,
                            "scale": 1,
                            "logical_size": [1280, 800],
                            "panels": {"Layers": [1030, 420, 242, 365]},
                            "cursor": cursor,
                            "status": "captured",
                        }
                        (out_dir / f"{state}.meta.json").write_text(json.dumps(meta))

            extra_gtk = root / "gtk" / "light"
            make_synthetic_frame(1280, 800, "light", "default", "gtk").save(extra_gtk / "hovered-layer-row.png")

            proc = subprocess.run(
                [sys.executable, str(TOOLS_DIR / "parity.py"), "--compare-only", str(root)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            summary = json.loads(proc.stdout)
            self.assertEqual(summary["pair_count"], 10)
            self.assertEqual(summary["gtk_only_count"], 1)
            self.assertEqual(summary["gpu_only_count"], 0)

            report_json = json.loads((root / "report.json").read_text())
            report_md = (root / "report.md").read_text()
            self.assertEqual(len(report_json["pairs"]), 10)
            self.assertIn("# GTK vs GPU Parity Report", report_md)
            self.assertIn("`blend-menu-open`", report_md)
            self.assertIn("`rename-editor`", report_md)
            self.assertIn("`light/hovered-layer-row`", report_md)

            for theme in ("light", "dark"):
                for state in parity.DEFAULT_STATES:
                    self.assertTrue((root / "pairs" / f"{theme}-{state}.png").is_file())
                    self.assertTrue((root / "pairs" / f"{theme}-{state}-diff.png").is_file())
                    self.assertTrue((root / "pairs" / "crops" / f"{theme}-{state}-layers.png").is_file())

            by_key = {(p["theme"], p["state"]): p for p in report_json["pairs"]}
            blend_dark = by_key[("dark", "blend-menu-open")]
            self.assertIsNotNone(blend_dark["role_colors"]["popup_surface"]["delta_e"])
            self.assertGreater(blend_dark["role_colors"]["popup_surface"]["delta_e"], 1.0)
            rename_light = by_key[("light", "rename-editor")]
            self.assertEqual(rename_light["cursor"], {"gtk": "text", "gpu": "unknown", "matched": None})
            self.assertIsNotNone(rename_light["role_colors"]["rename_input_fill"]["gtk"])

    def test_list_states_cli_outputs_valid_json(self):
        proc = subprocess.run(
            [sys.executable, str(TOOLS_DIR / "parity.py"), "--list-states"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        data = json.loads(proc.stdout)
        self.assertEqual(data["default_states"], list(parity.DEFAULT_STATES))
        self.assertGreaterEqual(len(data["states"]), 5)


if __name__ == "__main__":
    unittest.main()
