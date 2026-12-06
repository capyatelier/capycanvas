import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from PIL import Image, ImageDraw, PngImagePlugin

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import parity
import parity_a11y


def _scratch_dir():
    base = Path(os.environ.get("TMPDIR", "/mnt/localssd"))
    return tempfile.TemporaryDirectory(dir=str(base) if base.is_dir() else None, prefix="parity-test-")


def write_synthetic_capture_cell(
    root,
    host,
    theme,
    state,
    run_id="run-test-001",
    scale=1,
    logical_size=(1280, 800),
    fixture="none",
    brush_preset="G-Pen",
    status="captured",
    cursor=None,
    a11y=None,
    a11y_ok=True,
    menu_popup_mapped=None,
    rename_focused=None,
    rename_editable=None,
    write_png=True,
    write_sidecar=True,
    sidecar_override=None,
    append_manifest=True,
):
    out_dir = Path(root) / host / theme
    out_dir.mkdir(parents=True, exist_ok=True)
    w, h = logical_size
    px_w = int(round(w * scale))
    px_h = int(round(h * scale))
    png_path = out_dir / f"{state}.png"
    if write_png:
        img = make_synthetic_frame(w, h, theme, state, host)
        if (px_w, px_h) != (w, h):
            img = img.resize((px_w, px_h), Image.NEAREST)
        color = PngImagePlugin.PngInfo()
        color.add(b"sRGB", bytes([0]))
        img.save(png_path, pnginfo=color)
    a11y_doc = make_synthetic_a11y(host, state) if a11y is None else a11y
    a11y_path = out_dir / f"{state}.a11y.json"
    if a11y_doc is not None:
        a11y_path.write_text(json.dumps(a11y_doc))
    if cursor is None:
        cursor = parity.state_spec(state).expected_cursor or "default"
    if menu_popup_mapped is None:
        menu_popup_mapped = state == "blend-menu-open"
    if rename_focused is None and state == "rename-editor":
        rename_focused = True
    if rename_editable is None and state == "rename-editor":
        rename_editable = True
    blend_x = 1036 if host == "gtk" else 1035
    blend_y = 462 if host == "gtk" else 464
    blend_w = 112 if host == "gtk" else 113
    meta = {
        "workspace_id": parity.WORKSPACE_IDS[parity.state_spec(state).workspace],
        "run_id": run_id,
        "state": state,
        "host": host,
        "theme": theme,
        "scale": scale,
        "logical_size": [w, h],
        "fixture": fixture,
        "brush_preset": brush_preset,
        "reduced_motion": True,
        "png": str(png_path),
        "a11y": str(a11y_path),
        "a11y_ok": a11y_ok,
        "panels": {"Layers": [1030, 420, 242, 365]},
        "menu_popup_mapped": menu_popup_mapped,
        "cursor": cursor,
        "cursor_source": "gtk_device_surface" if host == "gtk" else "gpu_runtime_applied",
        "status": status,
        "exists": png_path.is_file(),
    }
    if state == "blend-menu-open":
        meta["opener_rect"] = [blend_x, blend_y, blend_w, 26]
        meta["popup_rect"] = [blend_x, blend_y + 28, 180, 120]
        if host == "gtk":
            meta["popup_rect_source"] = "gtk_gdk_popup_content"
        meta["target_rect"] = meta["popup_rect"]
    elif state == "rename-editor":
        meta["opener_rect"] = [1124, 532, 110, 18]
        meta["rename_rect"] = [1122, 530, 120, 24]
        meta["target_rect"] = meta["rename_rect"]
        meta["rename_focused"] = rename_focused
        meta["rename_editable"] = rename_editable
    if write_sidecar:
        sidecar_doc = dict(meta)
        if sidecar_override:
            sidecar_doc.update(sidecar_override)
        (out_dir / f"{state}.meta.json").write_text(json.dumps(sidecar_doc))
    if append_manifest:
        with (out_dir / "manifest.jsonl").open("a") as handle:
            handle.write(json.dumps(meta) + "\n")
    return meta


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
        with _scratch_dir() as tmp:
            root = Path(tmp)
            session = root / "session"
            ini_path, fc_path = parity.prepare_session_files(session, "dark")
            ini = ini_path.read_text()
            self.assertIn("gtk-theme-name=Adwaita", ini)
            self.assertNotIn("gtk-application-prefer-dark-theme", ini)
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
                run_id="run-iso-42",
                reduced_motion=True,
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
            self.assertEqual(env["CAPY_PARITY_RUN_ID"], "run-iso-42")
            self.assertEqual(env["CAPY_PARITY_REDUCED_MOTION"], "1")

    def test_extract_cargo_test_executable(self):
        with _scratch_dir() as tmp:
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
    def test_atspi_address_must_belong_to_private_runtime(self):
        runtime = Path("/mnt/localssd/parity-runtime")
        for address in (
            f"unix:path={runtime}/at-spi/bus",
            f"unix:path={runtime}/at-spi/bus_0,guid=abcdef123456",
        ):
            self.assertTrue(parity_a11y.private_atspi_address(address, runtime))
        for address in (
            "unix:path=/run/user/1000/at-spi/bus",
            f"unix:path={runtime}-other/at-spi/bus",
            f"unix:path={runtime}/at-spi/../bus",
            f"unix:path={runtime}/at-spi/bus;unix:path=/run/user/1000/at-spi/bus",
            f"unix:path={runtime}/at-spi/bus,guid=abcd;unix:path=/run/user/1000/at-spi/bus",
            f"unix:abstract={runtime}/at-spi/bus",
        ):
            self.assertFalse(parity_a11y.private_atspi_address(address, runtime))

    def test_drawer_check_state_matches_native_menu_button_point(self):
        nodes = [
            dict(role="menu item", name="", window_bounds=[1221, 620, 205, 32],
                 states=["showing", "visible", "checkable"]),
            dict(role="menu item", name="", window_bounds=[1221, 665, 205, 32],
                 states=["showing", "visible", "checkable", "checked"]),
        ]
        self.assertFalse(parity_a11y.select_node(nodes, "drawer-setting-off")["found"])
        self.assertEqual(parity_a11y.select_node(nodes, "drawer-setting-off@1323.5,636")["bounds"],
                         [1221, 620, 205, 32])
        self.assertFalse(parity_a11y.select_node(nodes, "drawer-setting-on@1323.5,636")["found"])
        self.assertTrue(parity_a11y.select_node(nodes, "drawer-setting-on@1323.5,681")["found"])
        self.assertFalse(parity_a11y.select_node(nodes, "drawer-setting-off@nan,636")["found"])

    def test_menuitem_query_finds_a_named_menu_item(self):
        visible = ["showing", "visible"]
        nodes = [
            dict(role="push button", name="New or import palette", path=[0, 1], window_bounds=[900, 400, 28, 28], states=visible),
            dict(role="menu item", name="New Palette…", path=[0, 2, 0], window_bounds=[880, 430, 160, 30], states=visible),
        ]
        self.assertEqual(parity_a11y.select_node(nodes, "menuitem:New Palette…")["bounds"], [880, 430, 160, 30])
        self.assertFalse(parity_a11y.select_node(nodes, "menuitem:New or import palette")["found"])

    def test_row_query_finds_page_rows_inside_the_dialog_only(self):
        visible = ["showing", "visible"]
        nodes = [
            dict(role="page tab", name="Color", path=[0, 1, 4], window_bounds=[86, 616, 78, 36], states=visible),
            dict(role="dialog", name="Preferences", path=[0, 2], window_bounds=[0, 0, 1440, 900], states=visible),
            dict(role="list item", name="", path=[0, 2, 5], window_bounds=[226, 168, 198, 42], states=visible),
            dict(role="label", name="Color", path=[0, 2, 5, 0], window_bounds=[254, 177, 142, 18], states=visible),
            dict(role="button", name="Size", path=[0, 2, 6], window_bounds=[498, 395, 444, 55], states=visible),
        ]
        self.assertEqual(parity_a11y.select_node(nodes, "row:Color")["bounds"], [226, 168, 198, 42])
        self.assertEqual(parity_a11y.select_node(nodes, "row:Size")["bounds"], [498, 395, 444, 55])
        self.assertFalse(parity_a11y.select_node(nodes[:1], "row:Color")["found"])

    def test_dialog_query_accepts_any_listed_title_and_returns_the_node_path(self):
        nodes = [dict(role="dialog", name="All recent colors and palettes", path=[0, 3], window_bounds=[360, 150, 720, 600], states=["showing", "visible"])]
        found = parity_a11y.select_node(nodes, "dialog:Edit Color|All recent colors")
        self.assertEqual((found["bounds"], found["path"]), ([360.0, 150.0, 720.0, 600.0], [0, 3]))
        self.assertFalse(parity_a11y.select_node(nodes, "dialog:Edit Color|Export")["found"])

    def test_chrome_queries_find_any_open_menu_the_zoom_readout_and_the_gtk_wheel(self):
        def node(role, name, path, bounds, **extra):
            return dict(role=role, name=name, path=path, window_bounds=bounds, states=["showing", "visible"], **extra)
        nodes = [
            node("button", "Zoom (Z)", [0], [6, 372, 36, 36]),
            node("button", "17% · 0°", [1], [1057, 864, 79, 30], description="Zoom"),
            node("grouping", "", [2], [86, 652, 242, 242]),
            node("button", "Use HSV square", [2, 0], [255, 669, 24, 24]),
        ]
        self.assertFalse(parity_a11y.select_node(nodes, "popup:")["found"])
        self.assertEqual(parity_a11y.select_node(nodes, "zoom-readout")["bounds"], [1057, 864, 79, 30])
        self.assertEqual(parity_a11y.select_node(nodes, "color-wheel")["bounds"], [108, 674, 198, 198])
        nodes.append(node("popup menu", "", [3], [1170, 37, 203, 610]))
        self.assertEqual(parity_a11y.select_node(nodes, "popup:")["bounds"], [1170, 37, 203, 610])

    def test_brush_scroller_locator_survives_scrolling_initial_preset_out_of_view(self):
        def node(role, name, path, bounds, **extra):
            return dict(role=role, name=name, path=path, window_bounds=bounds, states=["showing", "visible"], **extra)
        nodes = [
            node("panel", "", [0], [86, 48, 242, 278]),
            node("button", "", [0, 0], [86, 48, 95, 36], description="Tool Set"),
            node("label", "Tool Set", [0, 0, 0], [106, 53, 59, 18]),
            node("scroll pane", "", [0, 1], [86, 84, 242, 242]),
            node("label", "G-Pen", [0, 1, 0], [250, -35, 58, 26]),
            node("panel", "Tool", [1], [86, 332, 242, 278]),
            node("scroll pane", "", [1, 0], [86, 368, 242, 242]),
        ]
        self.assertFalse(parity_a11y.select_node(nodes, "panel:Tool Set/G-Pen")["found"])
        self.assertEqual(parity_a11y.select_node(nodes, "brushes-list")["bounds"], [86, 84, 242, 242])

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
            self.assertTrue(rename["focused"])
            self.assertTrue(rename["editable"])
            self.assertEqual(rename["bounds"], [1122.0, 530.0, 120.0, 24.0])

        gtk_toolbar = [
            {
                "path": [0, 0],
                "role": "push button",
                "name": "Pen (P)",
                "id": "",
                "states": ["visible", "showing", "pressed"],
                "window_bounds": [6, 48, 36, 36],
            },
            {
                "path": [0, 1],
                "role": "push button",
                "name": "Pencil (P)",
                "id": "",
                "states": ["visible", "showing"],
                "window_bounds": [44, 48, 36, 36],
            },
            {
                "path": [0, 2],
                "role": "push button",
                "name": "G-Pen",
                "id": "brush-1",
                "states": ["visible", "showing"],
                "window_bounds": [94, 92, 226, 54],
            },
        ]
        self.assertEqual(parity_a11y.select_node(gtk_toolbar, "tool-pen")["name"], "Pen (P)")
        self.assertEqual(parity_a11y.select_node(gtk_toolbar, "brush-gpen")["id"], "brush-1")
        self.assertEqual(parity_a11y.select_node(gtk_toolbar, "active-brush")["name"], "G-Pen")

    def test_extended_selectors_distinguish_native_tabs_rails_and_edited_menu(self):
        def node(role, name, path, bounds, **extra):
            return {"role": role, "name": name, "path": path, "window_bounds": bounds, "states": ["visible", "showing"], **extra}
        nodes = [
            node("button", "File", [0, 0], [48, 6, 41, 26]),
            node("button", "Edit", [0, 1], [91, 6, 43, 26]),
            node("menu", "", [0, 1, 0], [0, 32, 280, 600]),
            node("panel", "", [1], [1150, 529, 242, 365]),
            node("button", "", [1, 0], [1150, 529, 85, 36], description="Layers"),
            node("label", "Layers", [1, 0, 0], [1170, 534, 49, 18]),
            node("button", "", [2], [1398, 182, 36, 36], description="Layers"),
            node("panel", "", [3], [94, 376, 226, 36]),
            node("label", "Brush size", [3, 0], [94, 380, 73, 18]),
            node("slider", "", [3, 1], [130, 396, 114, 16], value=0.5),
            node("button", "32 px", [3, 2], [268, 386, 52, 26]),
        ]
        self.assertFalse(parity_a11y.select_node(nodes, "popup:File")["found"])
        self.assertTrue(parity_a11y.select_node(nodes, "popup:Edit")["found"])
        self.assertEqual(parity_a11y.select_node(nodes, "tab:Layers")["bounds"], [1150, 529, 85, 36])
        self.assertEqual(parity_a11y.select_node(nodes, "rail:Layers")["bounds"], [1398, 182, 36, 36])
        self.assertEqual(parity_a11y.select_node(nodes, "horizontal-size")["value"], 32.0)
        self.assertEqual(parity_a11y.select_node(nodes, "size-readout")["bounds"], [268, 386, 52, 26])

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
        for frame in (gtk_default, gtk_pressed):
            ImageDraw.Draw(frame).rectangle([1036, 462, 1042, 487], fill=(237, 237, 237))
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
        self.assertEqual(parity.extract_cursor({"cursor": "left_ptr"}), "default")
        self.assertEqual(parity.extract_cursor({"cursor": None}, {"picked_ancestry": [{"cursor": None}, {"cursor": "text"}]}), "text")
        self.assertEqual(parity.extract_cursor({"cursor": "none (per-control; capture excludes compositor cursor)"}), "unavailable")
        self.assertEqual(
            parity.compare_cursors("pointer", "pointer"),
            {
                "expected": None,
                "gtk": "pointer",
                "gpu": "pointer",
                "gtk_matches_expected": None,
                "gpu_matches_expected": None,
                "hosts_match": True,
                "matched": True,
                "status": "matched",
            },
        )
        self.assertEqual(
            parity.compare_cursors("pointer", "pointer", expected_cursor="default"),
            {
                "expected": "default",
                "gtk": "pointer",
                "gpu": "pointer",
                "gtk_matches_expected": False,
                "gpu_matches_expected": False,
                "hosts_match": True,
                "matched": False,
                "status": "mismatch",
            },
        )
        self.assertEqual(
            parity.compare_cursors("default", "default", expected_cursor="default"),
            {
                "expected": "default",
                "gtk": "default",
                "gpu": "default",
                "gtk_matches_expected": True,
                "gpu_matches_expected": True,
                "hosts_match": True,
                "matched": True,
                "status": "matched",
            },
        )
        self.assertEqual(
            parity.compare_cursors("text", "default", expected_cursor="text"),
            {
                "expected": "text",
                "gtk": "text",
                "gpu": "default",
                "gtk_matches_expected": True,
                "gpu_matches_expected": False,
                "hosts_match": False,
                "matched": False,
                "status": "mismatch",
            },
        )
        self.assertEqual(
            parity.compare_cursors("default", "unknown", expected_cursor="default"),
            {
                "expected": "default",
                "gtk": "default",
                "gpu": "unavailable",
                "gtk_matches_expected": True,
                "gpu_matches_expected": None,
                "hosts_match": None,
                "matched": None,
                "status": "unavailable",
            },
        )

    def test_match_a11y_nodes_missing_both_and_truncated_report_unavailable_incomplete(self):
        missing_both = parity.match_a11y_nodes(None, None)
        self.assertFalse(missing_both["available"])
        self.assertFalse(missing_both["complete"])
        self.assertEqual(missing_both["status"], "unavailable")
        self.assertIsNone(missing_both["matched_count"])
        self.assertIsNone(missing_both["missing_on_gpu_count"])
        self.assertIsNone(missing_both["max_abs_delta"])
        self.assertIsNone(missing_both["layers_scope"]["max_abs_delta"])

        gtk_a11y = make_synthetic_a11y("gtk", "default")
        missing_gpu = parity.match_a11y_nodes(gtk_a11y, None)
        self.assertFalse(missing_gpu["available"])
        self.assertFalse(missing_gpu["complete"])
        self.assertIsNone(missing_gpu["max_abs_delta"])

        gpu_truncated = make_synthetic_a11y("gpu", "default")
        gpu_truncated["truncated"] = True
        trunc_report = parity.match_a11y_nodes(gtk_a11y, gpu_truncated)
        self.assertTrue(trunc_report["available"])
        self.assertTrue(trunc_report["truncated"])
        self.assertFalse(trunc_report["complete"])
        self.assertEqual(trunc_report["status"], "truncated")

    def test_match_a11y_nodes_duplicate_name_multiplicity_mismatch_2_vs_1(self):
        panel_rect = [1030.0, 420.0, 242.0, 365.0]
        gtk_a11y = {
            "pid": 1000,
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1],
                    "role": "push button",
                    "name": "Duplicate action",
                    "id": "",
                    "states": ["visible", "showing"],
                    "window_bounds": [1040, 460, 40, 24],
                    "actions": ["click"],
                },
                {
                    "path": [0, 2],
                    "role": "push button",
                    "name": "Duplicate action",
                    "id": "",
                    "states": ["visible", "showing"],
                    "window_bounds": [1040, 500, 40, 24],
                    "actions": ["click"],
                },
            ],
        }
        gpu_a11y = {
            "pid": 2000,
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1],
                    "role": "push button",
                    "name": "Duplicate action",
                    "id": "",
                    "states": ["visible", "showing"],
                    "window_bounds": [1040, 460, 40, 24],
                    "actions": ["click"],
                },
            ],
        }
        report = parity.match_a11y_nodes(gtk_a11y, gpu_a11y, panel_rect, panel_rect)
        self.assertEqual(report["matched_count"], 0)
        self.assertEqual(report["ambiguous_count"], 1)
        self.assertEqual(report["multiplicity_mismatch_count"], 1)
        self.assertEqual(report["ambiguous_missing_on_gpu_count"], 1)
        self.assertEqual(report["total_missing_on_gpu_count"], 1)
        self.assertIsNone(report["max_abs_delta"])
        entry = report["ambiguous"][0]
        self.assertEqual(entry["gtk_count"], 2)
        self.assertEqual(entry["gpu_count"], 1)
        self.assertEqual(entry["count_delta"], -1)
        self.assertEqual(entry["multiplicity"], "2 vs 1")
        self.assertEqual(entry["missing_count"], 1)
        self.assertEqual(entry["extra_count"], 0)
        self.assertTrue(entry["in_layers"])

    def test_text_baseline_shift_inside_same_outer_rect_is_detected(self):
        outer = [100, 100, 120, 28]
        gtk_img = Image.new("RGB", (320, 240), (237, 237, 237))
        gpu_img = Image.new("RGB", (320, 240), (237, 237, 237))
        ImageDraw.Draw(gtk_img).rectangle([110, 108, 178, 117], fill=(46, 46, 50))
        ImageDraw.Draw(gpu_img).rectangle([110, 111, 178, 120], fill=(46, 46, 50))

        gtk_a11y = {
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1, 0],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": outer,
                }
            ],
        }
        gpu_a11y = {
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1, 0],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": outer,
                }
            ],
        }
        panel_rect = [80.0, 80.0, 200.0, 140.0]

        meta_only = parity.match_text_extents(gtk_a11y, gpu_a11y, None, None, panel_rect, panel_rect)
        self.assertEqual(len(meta_only), 1)
        self.assertFalse(meta_only[0]["has_text_extents"])
        self.assertEqual(meta_only[0]["gtk_extents_kind"], "outer_widget_only")

        raster_matches = parity.match_text_extents(
            gtk_a11y,
            gpu_a11y,
            None,
            None,
            panel_rect,
            panel_rect,
            gtk_img=gtk_img,
            gpu_img=gpu_img,
            scale=1.0,
            theme="light",
        )
        self.assertEqual(len(raster_matches), 1)
        row = raster_matches[0]
        self.assertTrue(row["has_text_extents"])
        self.assertEqual(row["outer_delta"]["dy"], 0.0)
        self.assertEqual(row["ink_delta"]["dy"], 3.0)
        self.assertEqual(row["baseline_dy"], 3.0)

    def test_identical_labels_exchanging_positions_are_detected(self):
        panel_rect = [1030.0, 420.0, 242.0, 365.0]
        gtk_a11y = {
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1, 0],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": [1048, 480, 72, 20],
                    "text_bounds": [1050, 482, 64, 16],
                },
                {
                    "path": [0, 1, 1],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": [1048, 540, 72, 20],
                    "text_bounds": [1050, 542, 64, 16],
                },
            ],
        }
        gpu_a11y = {
            "found": True,
            "truncated": False,
            "nodes": [
                {
                    "path": [0, 1, 0],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": [1048, 540, 72, 20],
                    "text_bounds": [1050, 542, 64, 16],
                },
                {
                    "path": [0, 1, 1],
                    "role": "label",
                    "name": "Normal",
                    "text": "Normal",
                    "states": ["visible", "showing"],
                    "window_bounds": [1048, 480, 72, 20],
                    "text_bounds": [1050, 482, 64, 16],
                },
            ],
        }
        matches = parity.match_text_extents(gtk_a11y, gpu_a11y, None, None, panel_rect, panel_rect)
        normal_rows = [row for row in matches if row["text"] == "Normal"]
        self.assertEqual(len(normal_rows), 2)
        dys = sorted(row["delta"]["dy"] for row in normal_rows)
        self.assertEqual(dys, [-60.0, 60.0])
        self.assertTrue(all(row["position_swapped"] for row in normal_rows))

    def test_flat_fill_one_channel_change_is_detected_while_edge_tolerance_is_separate(self):
        flat_a = Image.new("RGB", (60, 60), (237, 237, 237))
        flat_b = Image.new("RGB", (60, 60), (236, 237, 237))
        diff = parity.compute_image_diff(flat_a, flat_b, channel_tolerance=2)
        self.assertEqual(diff["tolerated_diff_pixels"], 0)
        self.assertGreater(diff["flat_diff_pixels"], 0)
        self.assertEqual(diff["flat_max_channel_error"], 1)
        self.assertFalse(diff["flat_exact_match"])
        self.assertEqual(diff["effective_diff_pixels"], diff["flat_diff_pixels"])

        sample_a = parity.sample_interior_mode(flat_a, [0, 0, 60, 60], 1.0)
        sample_b = parity.sample_interior_mode(flat_b, [0, 0, 60, 60], 1.0)
        color_cmp = parity.compare_color_samples(sample_a, sample_b)
        self.assertEqual(color_cmp["delta_rgb"], [-1, 0, 0])
        self.assertEqual(color_cmp["max_channel_delta"], 1)
        self.assertFalse(color_cmp["exact_match"])

        edge_a = Image.new("RGB", (60, 60), (237, 237, 237))
        edge_b = Image.new("RGB", (60, 60), (237, 237, 237))
        ImageDraw.Draw(edge_a).rectangle([30, 0, 59, 59], fill=(40, 40, 40))
        ImageDraw.Draw(edge_b).rectangle([30, 0, 59, 59], fill=(40, 40, 40))
        for y in range(60):
            edge_a.putpixel((29, y), (140, 140, 140))
            edge_b.putpixel((29, y), (141, 140, 140))
        edge_diff = parity.compute_image_diff(edge_a, edge_b, channel_tolerance=2)
        self.assertEqual(edge_diff["flat_diff_pixels"], 0)
        self.assertTrue(edge_diff["flat_exact_match"])
        self.assertEqual(edge_diff["edge_exact_diff_pixels"], 60)
        self.assertEqual(edge_diff["edge_tolerated_diff_pixels"], 0)
        self.assertEqual(edge_diff["effective_diff_pixels"], 0)

    def test_reference_flat_fill_does_not_become_a_tolerated_edge(self):
        gtk = Image.new("RGB", (10, 10), (100, 100, 100))
        gpu = gtk.copy()
        for y in range(0, 10, 2):
            ImageDraw.Draw(gpu).line((0, y, 9, y), fill=(101, 100, 100))
        diff = parity.compute_image_diff(gtk, gpu)
        self.assertEqual(diff["edge_pixels"], 0)
        self.assertEqual(diff["effective_diff_pixels"], 50)
        self.assertFalse(diff["flat_exact_match"])

    def test_border_is_not_a_text_baseline(self):
        for dy in (0, 4):
            img = Image.new("RGB", (40, 30), "white")
            draw = ImageDraw.Draw(img)
            draw.rectangle((0, 0, 39, 29), outline="black")
            draw.rectangle((10, 10 + dy, 25, 12 + dy), fill="black")
            self.assertIsNone(parity.measure_raster_text_ink(img, [0, 0, 40, 30]))
            result = parity.measure_raster_text_ink(img, [2, 2, 36, 26])
            self.assertEqual(result["ink_bounds"], [10.0, 10.0 + dy, 16.0, 3.0])
            self.assertEqual(result["baseline_y"], 13.0 + dy)
            self.assertEqual(result["baseline_kind"], "raster_ink_bottom_proxy")

    def test_gtk_popup_requires_native_geometry_not_accessibility_local_rect(self):
        for state, local, surface, content in (
            ("blend-menu-open", [1109, -25, 194, 615], [1090, 70, 236, 657], [1112, 96, 194, 615]),
            ("tooltip-pen", [0, 0, 73, 32], [-17, 66, 115, 74], [6, 88, 73, 32]),
        ):
            spec = parity.STATE_SPECS[state]
            a11y = make_synthetic_a11y("gtk", state)
            meta = {"host": "gtk", "popup_rect": local, "target_rect": local}
            self.assertIsNone(parity.find_popup_bounds(spec, a11y, meta))
            self.assertIsNone(parity.find_target_bounds(spec, a11y, meta))
            meta["popup_rect_source"] = "gtk_gdk_popup_surface"
            meta["popup_rect"] = surface
            self.assertIsNone(parity.find_popup_bounds(spec, a11y, meta))
            self.assertIsNone(parity.find_target_bounds(spec, a11y, meta))
            meta["popup_rect_source"] = "gtk_gdk_popup_content"
            meta["popup_rect"] = content
            self.assertEqual(parity.find_popup_bounds(spec, a11y, meta), content)
            self.assertEqual(parity.find_target_bounds(spec, a11y, meta), content)

    def test_header_hover_requires_an_observed_target_without_a_mapped_tooltip(self):
        spec = parity.STATE_SPECS["hover-header-tool"]
        node = {"role": "button", "name": "Zen mode (Tab)", "path": [1], "window_bounds": [6, 6, 36, 36], "states": ["visible", "showing"]}
        cap = {"meta": {"host": "gtk"}, "a11y": {"nodes": [node]}, "inventory": {}}
        for host, container, key, absent, present in [
            ("gtk", cap["inventory"], "native_tooltip", None, {"text": "Zen mode (Tab)"}),
            ("gpu", cap["meta"], "tooltip_popup_mapped", False, True),
        ]:
            cap["meta"]["host"] = host
            self.assertFalse(parity.captured_semantic(cap, spec, spec.target_query))
            container[key] = present
            self.assertFalse(parity.captured_semantic(cap, spec, spec.target_query))
            container[key] = absent
            self.assertTrue(parity.captured_semantic(cap, spec, spec.target_query))
        cap["a11y"]["nodes"] = []
        self.assertFalse(parity.captured_semantic(cap, spec, spec.target_query))

    def test_grip_dwell_requires_the_grab_cursor_and_the_panel_drag_tooltip(self):
        spec = parity.STATE_SPECS["cursor-grip"]
        self.assertEqual((spec.target_query, spec.action), ("layers-grip", "tooltip"))
        label = "Drag to move panel"
        self.assertEqual(spec.popup_region, f"tooltip:{label}")
        self.assertEqual(spec.verify_query, spec.popup_region)
        self.assertTrue(parity.compare_cursors("grab", "grab", spec.expected_cursor)["matched"])
        self.assertFalse(parity.compare_cursors("default", "default", spec.expected_cursor)["matched"])

        grip, popup = [1372, 535, 20, 24], [1282, 563, 158, 32]
        for host in ("gtk", "gpu"):
            meta = {"host": host, "opener_rect": grip, "popup_rect": popup, "popup_rect_source": "gtk_gdk_popup_content"}
            cap = {"meta": meta, "inventory": {}, "a11y": {"nodes": []}}
            self.assertEqual(parity.find_opener_bounds(spec, cap["a11y"], meta), grip)
            self.assertEqual(parity.find_target_bounds(spec, cap["a11y"], meta), popup)
            self.assertFalse(parity.captured_semantic(cap, spec, spec.verify_query))
            if host == "gtk":
                cap["inventory"]["native_tooltip"] = {"text": label, "rect": popup}
            else:
                cap["a11y"]["nodes"] = [{"role": "tool tip", "name": label, "path": [1],
                                         "window_bounds": popup, "states": ["visible", "showing"]}]
            self.assertTrue(parity.captured_semantic(cap, spec, spec.verify_query))

    def test_gtk_tooltip_needs_matching_popup_content_at_the_captured_location(self):
        spec = parity.STATE_SPECS["tooltip-pen"]
        rect = [0, 88, 73, 32]
        meta = {"host": "gtk", "popup_rect_source": "gtk_gdk_popup_content", "popup_rect": rect}
        cap = {"meta": meta, "a11y": {"nodes": []}, "inventory": {}}
        self.assertFalse(parity.captured_semantic(cap, spec, spec.verify_query))
        tip = {"text": "Pen (P)", "rect": [0, 0, 73, 32]}
        cap["inventory"]["native_tooltip"] = tip
        self.assertFalse(parity.captured_semantic(cap, spec, spec.verify_query))
        tip["rect"] = rect
        self.assertTrue(parity.captured_semantic(cap, spec, spec.verify_query))
        tip["text"] = "Zen mode (Tab)"
        self.assertFalse(parity.captured_semantic(cap, spec, spec.verify_query))

    def test_popup_interior_probe_skips_gtk_shadow_margin(self):
        gtk_img = Image.new("RGB", (1440, 900), (183, 183, 183))
        gpu_img = Image.new("RGB", (1440, 900), (183, 183, 183))
        ImageDraw.Draw(gtk_img).rectangle([1132, 0, 1280, 580], fill=(236, 236, 236))
        ImageDraw.Draw(gpu_img).rectangle([1155, 75, 1350, 899], fill=(237, 237, 237))
        gtk_sample = parity.sample_interior_mode(gtk_img, [1109.0, -25.0, 194.0, 615.0], 1.0)
        gpu_sample = parity.sample_interior_mode(gpu_img, [1155.0, 75.0, 196.0, 825.0], 1.0)
        cmp_res = parity.compare_color_samples(gtk_sample, gpu_sample)
        self.assertEqual(gtk_sample["rgb"], [236, 236, 236])
        self.assertEqual(gpu_sample["rgb"], [237, 237, 237])
        self.assertEqual(cmp_res["delta_rgb"], [1, 1, 1])
        self.assertFalse(cmp_res["exact_match"])

    def test_pair_sheet_handles_equal_and_mismatched_dimensions(self):
        with _scratch_dir() as tmp:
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
        with _scratch_dir() as tmp:
            root = Path(tmp)
            for host in ("gtk", "gpu"):
                for theme in ("light", "dark"):
                    for state in parity.DEFAULT_STATES:
                        write_synthetic_capture_cell(root, host, theme, state, run_id="run-e2e-1")

            extra_gtk = root / "gtk" / "light"
            make_synthetic_frame(1280, 800, "light", "default", "gtk").save(extra_gtk / "hovered-layer-row.png")

            proc = subprocess.run(
                [sys.executable, str(TOOLS_DIR / "parity.py"), "--compare-only", str(root),
                 "--states", ",".join(parity.DEFAULT_STATES)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr + proc.stdout)
            summary = json.loads(proc.stdout)
            self.assertEqual(summary["verdict"], "incomplete")
            self.assertGreater(summary["failed_elements"], 0)
            self.assertTrue(summary["acquisition_complete"])
            self.assertEqual(summary["run_id"], "run-e2e-1")
            self.assertEqual(summary["pair_count"], 10)
            self.assertEqual(summary["gtk_only_count"], 0)
            self.assertEqual(summary["gpu_only_count"], 0)
            self.assertIsNotNone(summary["max_bounds_delta"])

            report_json = json.loads((root / "report.json").read_text())
            report_md = (root / "report.md").read_text()
            self.assertEqual(len(report_json["pairs"]), 10)
            self.assertIn("# GTK vs GPU Parity Report", report_md)
            self.assertIn("`blend-menu-open`", report_md)
            self.assertIn("`rename-editor`", report_md)
            self.assertNotIn("`light/hovered-layer-row`", report_md)

            for theme in ("light", "dark"):
                for state in parity.DEFAULT_STATES:
                    self.assertTrue((root / "pairs" / f"{theme}-{state}.png").is_file())
                    self.assertTrue((root / "pairs" / f"{theme}-{state}-diff.png").is_file())
                    self.assertTrue((root / "pairs" / "crops" / f"{theme}-{state}-layers.png").is_file())
                self.assertTrue((root / "pairs" / "crops" / f"{theme}-blend-menu-open-opener.png").is_file())
                self.assertTrue((root / "pairs" / "crops" / f"{theme}-blend-menu-open-menu.png").is_file())

            by_key = {(p["theme"], p["state"]): p for p in report_json["pairs"]}
            blend_dark = by_key[("dark", "blend-menu-open")]
            self.assertIsNotNone(blend_dark["opener_crop"])
            self.assertIsNotNone(blend_dark["menu_crop"])
            self.assertNotEqual(blend_dark["opener_crop"]["gtk_rect"], blend_dark["menu_crop"]["gtk_rect"])
            self.assertIsNotNone(blend_dark["role_colors"]["popup_surface"]["delta_e"])
            self.assertGreater(blend_dark["role_colors"]["popup_surface"]["delta_e"], 1.0)
            rename_light = by_key[("light", "rename-editor")]
            self.assertEqual(rename_light["cursor"]["expected"], "text")
            self.assertEqual(rename_light["cursor"]["gtk"], "text")
            self.assertEqual(rename_light["cursor"]["gpu"], "text")
            self.assertEqual(rename_light["cursor"]["status"], "matched")
            self.assertTrue(rename_light["cursor"]["matched"])
            self.assertIsNotNone(rename_light["role_colors"]["rename_input_fill"]["gtk"])

    def test_compare_only_absent_capture_dir_exits_nonzero_and_reports_unavailable_bounds(self):
        with _scratch_dir() as tmp:
            absent = Path(tmp) / "does-not-exist"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(absent),
                    "--states",
                    "blend-menu-open",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(absent.exists())
            summary = json.loads(proc.stdout)
            self.assertFalse(summary["acquisition_complete"])
            self.assertEqual(summary["pair_count"], 0)
            self.assertEqual(summary["missing_both_count"], 2)
            self.assertEqual(summary["missing_cell_count"], 4)
            self.assertIsNone(summary["max_bounds_delta"])

    def test_stale_output_dir_skipped_manifest_overrides_prior_captured_sidecar(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            write_synthetic_capture_cell(root, "gtk", "light", "blend-menu-open", run_id="run-old")
            write_synthetic_capture_cell(root, "gpu", "light", "blend-menu-open", run_id="run-new")
            gtk_dir = root / "gtk" / "light"
            skipped_row = {
                "run_id": "run-new",
                "state": "blend-menu-open",
                "host": "gtk",
                "theme": "light",
                "scale": 1,
                "logical_size": [1280, 800],
                "fixture": "none",
                "status": "skipped",
                "exists": True,
            }
            with (gtk_dir / "manifest.jsonl").open("a") as handle:
                handle.write(json.dumps(skipped_row) + "\n")

            proc = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(root),
                    "--themes",
                    "light",
                    "--states",
                    "blend-menu-open",
                    "--run-id",
                    "run-new",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0)
            summary = json.loads(proc.stdout)
            self.assertFalse(summary["acquisition_complete"])
            self.assertEqual(summary["pair_count"], 0)
            self.assertEqual(summary["skipped_cell_count"], 1)
            self.assertEqual(summary["stale_cell_count"], 1)
            self.assertIsNone(summary["max_bounds_delta"])

    def test_mismatched_scale_between_gtk_and_gpu_fails_acquisition(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            write_synthetic_capture_cell(root, "gtk", "light", "default", run_id="run-scale", scale=1)
            write_synthetic_capture_cell(root, "gpu", "light", "default", run_id="run-scale", scale=2)
            proc = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(root),
                    "--themes",
                    "light",
                    "--states",
                    "default",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0)
            summary = json.loads(proc.stdout)
            self.assertFalse(summary["acquisition_complete"])
            self.assertEqual(summary["pair_failure_count"], 1)
            self.assertTrue(any("scale_mismatch" in issue for issue in summary["acquisition_issues"]))

    def test_truncated_a11y_brush_mismatch_and_pressed_popup_fail_acquisition(self):
        with _scratch_dir() as tmp:
            root_trunc = Path(tmp) / "trunc"
            write_synthetic_capture_cell(root_trunc, "gtk", "light", "default", run_id="run-t")
            trunc_a11y = make_synthetic_a11y("gpu", "default")
            trunc_a11y["truncated"] = True
            write_synthetic_capture_cell(root_trunc, "gpu", "light", "default", run_id="run-t", a11y=trunc_a11y)
            proc = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(root_trunc),
                    "--themes",
                    "light",
                    "--states",
                    "default",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0)
            summary = json.loads(proc.stdout)
            self.assertFalse(summary["acquisition_complete"])
            self.assertEqual(summary["truncated_cell_count"], 1)

            root_brush = Path(tmp) / "brush"
            write_synthetic_capture_cell(root_brush, "gtk", "light", "default", run_id="run-b", brush_preset="Pencil")
            write_synthetic_capture_cell(root_brush, "gpu", "light", "default", run_id="run-b", brush_preset="G-Pen")
            proc_b = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(root_brush),
                    "--themes",
                    "light",
                    "--states",
                    "default",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc_b.returncode, 0)
            summary_b = json.loads(proc_b.stdout)
            self.assertTrue(any("brush_mismatch" in issue for issue in summary_b["acquisition_issues"]))

            root_pressed = Path(tmp) / "pressed"
            write_synthetic_capture_cell(root_pressed, "gtk", "light", "pressed", run_id="run-p", menu_popup_mapped=False)
            write_synthetic_capture_cell(root_pressed, "gpu", "light", "pressed", run_id="run-p", menu_popup_mapped=True)
            proc_p = subprocess.run(
                [
                    sys.executable,
                    str(TOOLS_DIR / "parity.py"),
                    "--compare-only",
                    str(root_pressed),
                    "--themes",
                    "light",
                    "--states",
                    "pressed",
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc_p.returncode, 0)
            summary_p = json.loads(proc_p.stdout)
            self.assertTrue(any("unexpected_popup_mapped" in issue for issue in summary_p["acquisition_issues"]))

    def test_capture_identity_is_not_inferred_from_directory(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            row = write_synthetic_capture_cell(root, "gtk", "light", "default", append_manifest=False)
            row.update(host="gpu", theme="dark")
            (root / "gtk/light/manifest.jsonl").write_text(json.dumps(row) + "\n")
            check = parity.inspect_expected_cell(root, "gtk", "light", "default")
            self.assertFalse(check["valid"])
            self.assertIn("host_identity_mismatch", check["reasons"])
            self.assertIn("theme_identity_mismatch", check["reasons"])

    def test_manifest_does_not_reuse_external_old_artifacts(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            row = write_synthetic_capture_cell(root / "old", "gtk", "light", "default")
            new_theme = root / "new/gtk/light"
            new_theme.mkdir(parents=True)
            (new_theme / "manifest.jsonl").write_text(json.dumps(row) + "\n")
            check = parity.inspect_expected_cell(root / "new", "gtk", "light", "default")
            self.assertFalse(check["valid"])
            self.assertIn("missing_png", check["reasons"])

    def test_shift_rejects_incompatible_baseline(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            for host in parity.DEFAULT_HOSTS:
                write_synthetic_capture_cell(root, host, "light", "default", scale=2)
                write_synthetic_capture_cell(root, host, "light", "hovered", scale=1)
            report = parity.compare_directory(root, themes=["light"], states=["hovered"])
            self.assertFalse(report["acquisition"]["complete"])
            self.assertIn("baseline_configuration_mismatch", report["pairs"][1]["acquisition_reasons"])
            self.assertIn("state_overlay_shift_unavailable", report["pairs"][1]["acquisition_reasons"])

    def test_required_observations_cannot_report_complete(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            for host in parity.DEFAULT_HOSTS:
                row = write_synthetic_capture_cell(root, host, "light", "hovered", brush_preset="unknown", cursor="unavailable", append_manifest=False)
                row["target_rect"] = [9000, 9000, 10, 10]
                (root / host / "light/manifest.jsonl").write_text(json.dumps(row) + "\n")
            report = parity.compare_directory(root, themes=["light"], states=["hovered"])
            self.assertFalse(report["acquisition"]["complete"])
            self.assertIn(["light", "default"], report["acquisition"]["missing_both"])
            pair = report["pairs"][0]
            self.assertFalse(pair["acquisition_valid"])
            self.assertEqual(set(pair["acquisition_reasons"]), {"brush_unavailable", "active_crop_unavailable", "cursor_unavailable", "state_overlay_shift_unavailable"})

    def test_extended_group_reports_actual_drag_value_and_retains_unobserved_capture(self):
        with _scratch_dir() as tmp:
            root = Path(tmp)
            state = "slider-mid-drag"
            for host, after in (("gtk", 48.0), ("gpu", 169.0)):
                row = write_synthetic_capture_cell(root, host, "light", state, scale=2, append_manifest=False)
                row["target_rect"] = [100.0, 100.0, 114.0, 16.0]
                directory = root / host / "light"
                (directory / "manifest.jsonl").write_text(json.dumps(row) + "\n")
                (directory / f"{state}.journey.json").write_text(json.dumps({"run_id": row["run_id"], "state": state, "observed": True, "before_value": 18, "after_value": after, "restored_value": 18, "reduced_motion": True}))
            report = parity.compare_directory(root, themes=["light"], states=[state], expected_scale=2)
            self.assertTrue(report["acquisition"]["complete"], report["acquisition"]["issues"])
            pair = report["pairs"][0]
            self.assertEqual(pair["journey"]["value_delta"], 121.0)
            self.assertEqual(pair["journey"]["change_delta"], 121.0)
            self.assertIsNone(pair["layers_crop"])
            self.assertIsNotNone(pair["active_crop"])
            (root / "gpu" / "light" / f"{state}.journey.json").unlink()
            report = parity.compare_directory(root, themes=["light"], states=[state])
            self.assertFalse(report["acquisition"]["complete"])
            self.assertEqual(len(report["pairs"]), 1)
            self.assertIn("gpu_native_observation_unavailable", report["pairs"][0]["acquisition_reasons"])
            self.assertTrue(Path(report["pairs"][0]["pair_png"]).is_file())

    def test_clock_receipt_checks_current_time_not_pixel_equality_across_runs(self):
        self.assertTrue(parity.clock_current("00:00", 86400000, 0))
        self.assertTrue(parity.clock_current("11:59 PM", 86400000, 0))
        self.assertFalse(parity.clock_current("12:30", 86400000, 0))
        self.assertIsNone(parity.clock_current(None, 86400000, 0))

    def test_offscreen_filter_button_does_not_match_visible_toolbar_button(self):
        def pencil(bounds):
            return {"role": "button", "name": "Pencil", "window_bounds": bounds, "states": ["visible", "showing"]}
        gtk = {"found": True, "nodes": [pencil([1158, 3557, 226, 64])], "truncated": False}
        gpu = {"found": True, "nodes": [pencil([44, 48, 36, 36])], "truncated": False}
        viewport = [0, 0, 1440, 900]
        result = parity.match_a11y_nodes(gtk, gpu, gtk_viewport=viewport, gpu_viewport=viewport)
        self.assertEqual(result["matched_count"], 0)
        self.assertEqual(result["gtk_offscreen_actionable_count"], 1)
        self.assertEqual(result["gpu_offscreen_actionable_count"], 0)
        self.assertEqual(result["extra_on_gpu_count"], 1)

    def test_drawer_setup_requires_actual_named_toggle_menu_item(self):
        option = {"name": "Open individual panels", "role": "check menu item", "window_bounds": [50, 100, 180, 30], "states": ["visible", "showing"]}
        self.assertTrue(parity_a11y.select_node([option], "drawer-setting-off")["found"])
        self.assertFalse(parity_a11y.select_node([option], "drawer-setting-on")["found"])
        checked = dict(option, states=["visible", "showing", "checked"])
        self.assertTrue(parity_a11y.select_node([checked], "drawer-setting-on")["found"])
        self.assertFalse(parity_a11y.select_node([checked], "drawer-setting-off")["found"])
        self.assertFalse(parity_a11y.select_node([dict(option, role="button")], "drawer-setting-off")["found"])
        self.assertFalse(parity_a11y.select_node([option, dict(option)], "drawer-setting-off")["found"])

    def test_authored_id_requires_unique_visible_native_control(self):
        row = {"id": "layer-row-3", "name": "Layer 3 layer row", "role": "list item", "window_bounds": [1150, 630, 242, 36], "states": ["visible", "showing"]}
        name = {"id": "layer-3-name", "name": "Layer 3", "role": "button", "window_bounds": [1213, 630, 179, 36], "states": ["visible", "showing"]}
        query = "author-id:layer-row-3"
        self.assertEqual(parity_a11y.select_node([row, name], query)["bounds"], [1150, 630, 242, 36])
        self.assertFalse(parity_a11y.select_node([name], query)["found"])
        self.assertFalse(parity_a11y.select_node([row, dict(row)], query)["found"])
        self.assertFalse(parity_a11y.select_node([dict(row, states=["visible"])], query)["found"])

    def test_panel_requires_visible_contained_semantic_content(self):
        panel = {"path": [0, 0], "role": "panel", "name": "Color", "window_bounds": [86, 616, 242, 278], "states": ["visible", "showing"]}
        marker = {"path": [0, 0, 1], "role": "button", "name": "Foreground color", "window_bounds": [94, 840, 38, 38], "states": ["visible", "showing"]}
        query = "panel:Color/Foreground color"
        self.assertFalse(parity_a11y.select_node([panel], query)["found"])
        self.assertFalse(parity_a11y.select_node([panel, dict(marker, path=[0, 1])], query)["found"])
        self.assertFalse(parity_a11y.select_node([panel, dict(marker, window_bounds=[1300, 840, 38, 38])], query)["found"])
        self.assertTrue(parity_a11y.select_node([panel, marker], query)["found"])

    def test_element_groups_leave_default_slice_and_emit_shared_recipe(self):
        self.assertEqual(tuple(parity.DEFAULT_STATES), ("default", "hovered", "pressed", "blend-menu-open", "rename-editor"))
        self.assertIn("header-menu-switch-edit", parity.STATE_GROUPS["p3"])
        self.assertIn("drawer", parity.STATE_GROUPS["p4"])
        self.assertIn("slider-mid-drag", parity.STATE_GROUPS["p5"])
        self.assertIn("panel-waveform", parity.STATE_GROUPS["p6"])
        recipe = parity.journey_environment(["header-menu-switch-edit"]).split("\t")
        self.assertEqual(recipe, ["header-menu-switch-edit", "click:button:File", "button:Edit", "switch-menu", "popup:Edit", "escape", "0"])

    def test_list_states_cli_outputs_valid_json(self):
        proc = subprocess.run(
            [sys.executable, str(TOOLS_DIR / "parity.py"), "--list-states"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        data = json.loads(proc.stdout)
        self.assertEqual(data["default_states"], list(parity.FULL_STATES))
        self.assertGreaterEqual(len(data["states"]), 5)


if __name__ == "__main__":
    unittest.main()
