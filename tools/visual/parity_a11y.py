#!/usr/bin/env python3
import argparse
import json
import sys
import time
from pathlib import Path


def valid_bounds(bounds):
    if not isinstance(bounds, (list, tuple)) or len(bounds) != 4:
        return False
    return all(isinstance(v, (int, float)) for v in bounds) and bounds[2] > 0 and bounds[3] > 0


def center_of(bounds):
    return [round(float(bounds[0]) + float(bounds[2]) * 0.5, 2), round(float(bounds[1]) + float(bounds[3]) * 0.5, 2)]


def rect_contains_point(bounds, point):
    return bounds[0] <= point[0] <= bounds[0] + bounds[2] and bounds[1] <= point[1] <= bounds[1] + bounds[3]


def normalize_role(role):
    value = (role or "").strip().lower()
    aliases = {
        "push button": "button",
        "toggle button": "button",
        "menu button": "button",
        "combo box": "combobox",
        "check box": "checkbox",
        "page tab": "tab",
        "page tab list": "tablist",
        "entry": "text",
        "text entry": "text",
        "menu item": "menuitem",
        "check menu item": "menuitem",
        "radio menu item": "menuitem",
        "popup menu": "menu",
        "list item": "row",
        "table row": "row",
    }
    return aliases.get(value, value)


def _node_result(node, extra=None):
    bounds = [float(v) for v in node["window_bounds"]]
    states = list(node.get("states") or [])
    result = {
        "found": True,
        "name": node.get("name") or "",
        "role": node.get("role") or "",
        "id": node.get("id") or "",
        "bounds": bounds,
        "center": center_of(bounds),
        "states": states,
        "focused": "focused" in states,
        "editable": "editable" in states,
        "actions": node.get("actions") or [],
        "text": node.get("text"),
    }
    if extra:
        result.update(extra)
    return result


def a11y_completeness(a11y_doc):
    if not isinstance(a11y_doc, dict):
        return {
            "available": False,
            "found": False,
            "truncated": False,
            "node_count": 0,
            "complete": False,
            "reason": "missing",
        }
    found = a11y_doc.get("found") is not False
    truncated = bool(a11y_doc.get("truncated"))
    nodes = a11y_doc.get("nodes")
    if not found:
        return {
            "available": False,
            "found": False,
            "truncated": truncated,
            "node_count": 0,
            "complete": False,
            "reason": "not_found",
        }
    if not isinstance(nodes, list):
        return {
            "available": False,
            "found": True,
            "truncated": truncated,
            "node_count": 0,
            "complete": False,
            "reason": "missing_nodes",
        }
    return {
        "available": True,
        "found": True,
        "truncated": truncated,
        "node_count": len(nodes),
        "complete": not truncated,
        "reason": "truncated" if truncated else "ok",
    }


def _is_showing(node):
    states = set(node.get("states") or [])
    if not states:
        return True
    return "visible" in states and "showing" in states


def _layers_panel_rect(nodes):
    for node in nodes:
        if not valid_bounds(node.get("window_bounds")) or not _is_showing(node):
            continue
        role = normalize_role(node.get("role"))
        name = (node.get("name") or "").strip().casefold()
        if role == "panel" and name == "layers":
            return [float(v) for v in node["window_bounds"]]

    tab_label = None
    for node in nodes:
        if not valid_bounds(node.get("window_bounds")) or not _is_showing(node):
            continue
        role = normalize_role(node.get("role"))
        name = (node.get("name") or "").strip().casefold()
        if role in ("label", "tab") and name == "layers":
            tab_label = [float(v) for v in node["window_bounds"]]
            break

    if tab_label is None:
        return None

    anchor_pt = [tab_label[0] + 4.0, tab_label[1] + 4.0]
    candidates = []
    for node in nodes:
        if not valid_bounds(node.get("window_bounds")) or not _is_showing(node):
            continue
        if normalize_role(node.get("role")) != "panel":
            continue
        bounds = [float(v) for v in node["window_bounds"]]
        if bounds[2] < 160 or bounds[3] < 180 or bounds[2] > 600:
            continue
        if rect_contains_point(bounds, anchor_pt) and abs(bounds[1] - tab_label[1]) <= 24:
            candidates.append(bounds)
    if candidates:
        candidates.sort(key=lambda r: (r[2] * r[3], -r[3]))
        return candidates[0]
    return None


def _in_layers(node, layers_rect):
    if layers_rect is None:
        return True
    bounds = node.get("window_bounds")
    if not valid_bounds(bounds):
        return False
    return rect_contains_point(layers_rect, center_of(bounds))


def _is_ancestor_path(parent_path, child_path):
    return len(child_path) > len(parent_path) and child_path[:len(parent_path)] == parent_path


def select_node(nodes, query_kind):
    visible = [n for n in nodes if valid_bounds(n.get("window_bounds")) and _is_showing(n)]

    if query_kind == "frame":
        frames = [n for n in visible if normalize_role(n.get("role")) in ("frame", "window")]
        if frames:
            frames.sort(key=lambda n: n["window_bounds"][2] * n["window_bounds"][3], reverse=True)
            return _node_result(frames[0])
        return {"found": False}

    layers_rect = _layers_panel_rect(visible)

    if query_kind == "layers-panel":
        if layers_rect is None:
            return {"found": False}
        return {
            "found": True,
            "name": "Layers",
            "role": "panel",
            "id": "",
            "bounds": layers_rect,
            "center": center_of(layers_rect),
            "states": ["showing", "visible"],
            "actions": [],
            "text": None,
        }

    if query_kind == "layer-blend":
        candidates = []
        for node in visible:
            if not _in_layers(node, layers_rect):
                continue
            role = normalize_role(node.get("role"))
            name = (node.get("name") or "").strip().casefold()
            nid = (node.get("id") or "").strip().casefold()
            states = set(node.get("states") or [])
            if nid in ("layer-blend", "layer-blend-mode"):
                candidates.append((0, node))
            elif role in ("button", "combobox") and name in ("layer blend mode", "blend mode"):
                score = 1 if ("has-popup" in states or "click" in (node.get("actions") or [])) else 2
                candidates.append((score, node))
        if candidates:
            candidates.sort(key=lambda item: (item[0], item[1]["window_bounds"][1]))
            return _node_result(candidates[0][1])
        return {"found": False}

    if query_kind == "new-layer":
        for node in visible:
            if not _in_layers(node, layers_rect):
                continue
            role = normalize_role(node.get("role"))
            name = (node.get("name") or "").strip().casefold()
            nid = (node.get("id") or "").strip().casefold()
            if role == "button" and (name == "new layer" or nid == "layer-new"):
                return _node_result(node)
        return {"found": False}

    if query_kind in ("active-layer-row", "active-layer-name"):
        rows = []
        for node in visible:
            if not _in_layers(node, layers_rect):
                continue
            role = normalize_role(node.get("role"))
            name = (node.get("name") or "").strip().casefold()
            if role == "row" and name != "add paper":
                rows.append(node)
        rows.sort(key=lambda n: n["window_bounds"][1])
        if not rows:
            return {"found": False}
        selected_rows = [r for r in rows if "selected" in (r.get("states") or [])]
        row = selected_rows[0] if selected_rows else rows[0]
        if query_kind == "active-layer-row":
            return _node_result(row)

        row_path = row.get("path") or []
        row_bounds = row["window_bounds"]
        name_candidates = []
        for node in visible:
            if node is row:
                continue
            node_path = node.get("path") or []
            same_subtree = bool(row_path) and _is_ancestor_path(row_path, node_path)
            inside_row = rect_contains_point(row_bounds, center_of(node["window_bounds"]))
            if not (same_subtree or inside_row):
                continue
            role = normalize_role(node.get("role"))
            nid = (node.get("id") or "").strip().casefold()
            label = (node.get("name") or "").strip()
            if nid.endswith("-name"):
                name_candidates.append((0, node))
            elif role == "label" and label:
                name_candidates.append((1, node))
            elif role == "button" and label and label.casefold() not in (
                "hide layer",
                "show layer",
                "visibility",
                "selected",
                "edit layer content",
                "select layer without changing drawing target",
            ):
                name_candidates.append((2, node))
        if name_candidates:
            name_candidates.sort(key=lambda item: (item[0], -item[1]["window_bounds"][2]))
            return _node_result(name_candidates[0][1])
        return _node_result(row)

    if query_kind == "blend-menu":
        items = [n for n in visible if normalize_role(n.get("role")) == "menuitem"]
        menus = [n for n in visible if normalize_role(n.get("role")) == "menu"]
        if menus:
            menus.sort(key=lambda n: n["window_bounds"][2] * n["window_bounds"][3], reverse=True)
            return _node_result(menus[0], {"menu_item_count": len(items)})
        if items:
            x0 = min(n["window_bounds"][0] for n in items)
            y0 = min(n["window_bounds"][1] for n in items)
            x1 = max(n["window_bounds"][0] + n["window_bounds"][2] for n in items)
            y1 = max(n["window_bounds"][1] + n["window_bounds"][3] for n in items)
            bounds = [float(x0), float(y0), float(x1 - x0), float(y1 - y0)]
            return {
                "found": True,
                "name": "Blend menu",
                "role": "menu",
                "id": "",
                "bounds": bounds,
                "center": center_of(bounds),
                "states": ["showing", "visible"],
                "focused": False,
                "editable": False,
                "actions": [],
                "text": None,
                "menu_item_count": len(items),
            }
        return {"found": False}

    if query_kind == "rename-entry":
        entries = []
        for node in visible:
            if not _in_layers(node, layers_rect):
                continue
            role = normalize_role(node.get("role"))
            nid = (node.get("id") or "").strip().casefold()
            name = (node.get("name") or "").strip().casefold()
            states = set(node.get("states") or [])
            if role == "text" and nid != "layer-opacity" and "opacity" not in name:
                if "focused" in states and "editable" in states:
                    priority = 0
                elif "rename" in nid or "rename" in name or "focused" in states:
                    priority = 1
                else:
                    priority = 2
                entries.append((priority, node))
        if entries:
            entries.sort(key=lambda item: (item[0], item[1]["window_bounds"][1]))
            return _node_result(entries[0][1])
        return {"found": False}

    if query_kind == "tool-pen":
        candidates = []
        for node in visible:
            if normalize_role(node.get("role")) != "button":
                continue
            name = (node.get("name") or "").strip().casefold()
            if name == "pen" or name.startswith("pen (") or name.startswith("pen ·"):
                candidates.append((0 if node["window_bounds"][0] < 100 else 1, node))
        if candidates:
            candidates.sort(key=lambda item: (item[0], item[1]["window_bounds"][1], item[1]["window_bounds"][0]))
            return _node_result(candidates[0][1])
        return {"found": False}

    if query_kind == "brush-gpen":
        candidates = []
        for node in visible:
            role = normalize_role(node.get("role"))
            nid = (node.get("id") or "").strip().casefold()
            name = (node.get("name") or "").strip().casefold()
            if nid == "brush-1" and role == "button":
                candidates.append((0, node))
            elif role == "button" and name == "g-pen":
                candidates.append((1, node))
            elif role == "label" and name == "g-pen":
                candidates.append((2, node))
        if candidates:
            candidates.sort(key=lambda item: (item[0], item[1]["window_bounds"][1], item[1]["window_bounds"][0]))
            return _node_result(candidates[0][1])
        return {"found": False}

    if query_kind == "active-brush":
        pen_tool = select_node(visible, "tool-pen")
        gpen_node = select_node(visible, "brush-gpen")
        if pen_tool.get("found") and "pressed" in (pen_tool.get("states") or []) and gpen_node.get("found"):
            return {
                "found": True,
                "name": "G-Pen",
                "role": gpen_node.get("role") or "button",
                "id": gpen_node.get("id") or "",
                "bounds": gpen_node["bounds"],
                "center": gpen_node["center"],
                "states": gpen_node.get("states") or [],
                "focused": False,
                "editable": False,
                "actions": gpen_node.get("actions") or [],
                "text": "G-Pen",
            }
        for node in visible:
            role = normalize_role(node.get("role"))
            states = set(node.get("states") or [])
            if role == "button" and "pressed" in states and node["window_bounds"][0] < 100:
                raw_name = (node.get("name") or "").strip()
                clean = raw_name.split(" (", 1)[0].split(" ·", 1)[0].strip()
                if clean:
                    return _node_result(node, {"name": clean, "text": clean})
        return {"found": False}

    raise ValueError(f"Unknown query kind: {query_kind}")


def enable_atspi_bus(timeout_secs=8.0):
    import gi

    gi.require_version("Gio", "2.0")
    gi.require_version("GLib", "2.0")
    from gi.repository import Gio, GLib

    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    deadline = time.monotonic() + timeout_secs
    while True:
        try:
            for prop in ("IsEnabled", "ScreenReaderEnabled"):
                bus.call_sync(
                    "org.a11y.Bus",
                    "/org/a11y/bus",
                    "org.freedesktop.DBus.Properties",
                    "Set",
                    GLib.Variant("(ssv)", ("org.a11y.Status", prop, GLib.Variant("b", True))),
                    None,
                    Gio.DBusCallFlags.NONE,
                    2000,
                    None,
                )
            address = bus.call_sync(
                "org.a11y.Bus",
                "/org/a11y/bus",
                "org.a11y.Bus",
                "GetAddress",
                None,
                GLib.VariantType("(s)"),
                Gio.DBusCallFlags.NONE,
                2000,
                None,
            ).unpack()[0]
            return address
        except Exception as err:
            if time.monotonic() >= deadline:
                raise RuntimeError(f"AT-SPI bus not ready: {err}") from err
            time.sleep(0.05)


def collect_atspi_tree(pid, wait_secs=5.0, max_nodes=10000, max_depth=60, include_text_bounds=True):
    import gi

    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi

    Atspi.init()

    def safe(fn, fallback=None):
        try:
            return fn()
        except Exception:
            return fallback

    def desktop_apps():
        desktop = Atspi.get_desktop(0)
        return [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]

    app = None
    deadline = time.monotonic() + wait_secs
    while time.monotonic() < deadline:
        for candidate in safe(desktop_apps, []):
            if candidate and safe(candidate.get_process_id) == pid:
                app = candidate
                break
        if app is not None:
            break
        time.sleep(0.05)

    rows = []
    truncated = False

    if app is not None:
        def visit(node, path, depth):
            nonlocal truncated
            if node is None:
                return
            if len(rows) >= max_nodes or depth > max_depth:
                truncated = True
                return

            def get_bounds(coord):
                if not safe(node.is_component, False):
                    return None
                rect = safe(lambda: node.get_component_iface().get_extents(coord))
                if rect is None:
                    return None
                return [rect.x, rect.y, rect.width, rect.height]

            role = safe(node.get_role_name)
            attrs = safe(node.get_attributes, {})
            states = safe(lambda: [s.value_nick for s in node.get_state_set().get_states()], [])
            window_bounds = get_bounds(Atspi.CoordType.WINDOW)
            screen_bounds = get_bounds(Atspi.CoordType.SCREEN)
            showing = "visible" in states and "showing" in states and valid_bounds(window_bounds)

            text = None
            text_bounds = None
            if include_text_bounds and showing and safe(node.is_text, False):
                text_iface = safe(node.get_text_iface)
                count = (
                    safe(lambda: text_iface.get_character_count(), 0)
                    if text_iface is not None
                    else safe(node.get_character_count, 0)
                ) or 0
                if count > 0:
                    clipped = min(count, 1000)
                    if text_iface is not None:
                        text = safe(lambda: text_iface.get_text(0, clipped))
                        ext = safe(lambda: text_iface.get_range_extents(0, min(count, 500), Atspi.CoordType.WINDOW))
                    else:
                        text = safe(lambda: Atspi.Text.get_text(node, 0, clipped))
                        ext = safe(lambda: Atspi.Text.get_range_extents(node, 0, min(count, 500), Atspi.CoordType.WINDOW))
                    if ext is not None and ext.width > 0 and ext.height > 0:
                        text_bounds = [ext.x, ext.y, ext.width, ext.height]

            value = safe(node.get_current_value) if safe(node.is_value, False) else None
            actions = []
            if safe(node.is_action, False):
                action_iface = safe(node.get_action_iface)
                if action_iface is not None:
                    n_actions = safe(action_iface.get_n_actions, 0) or 0
                    actions = safe(lambda: [action_iface.get_action_name(i) for i in range(n_actions)], [])
                else:
                    n_actions = safe(node.get_n_actions, 0) or 0
                    actions = safe(lambda: [Atspi.Action.get_action_name(node, i) for i in range(n_actions)], [])

            rows.append(
                {
                    "path": path,
                    "role": role,
                    "name": safe(node.get_name),
                    "description": safe(node.get_description),
                    "id": safe(node.get_accessible_id),
                    "attributes": attrs,
                    "states": states,
                    "window_bounds": window_bounds,
                    "screen_bounds": screen_bounds,
                    "value": value,
                    "text": text,
                    "text_bounds": text_bounds,
                    "actions": actions,
                }
            )

            raw_child_count = safe(node.get_child_count, 0) or 0
            if raw_child_count > 2000:
                truncated = True
            child_count = min(raw_child_count, 2000)
            for idx in range(child_count):
                visit(safe(lambda i=idx: node.get_child_at_index(i)), path + [idx], depth + 1)

        visit(app, [], 0)

    return {
        "pid": pid,
        "found": app is not None,
        "applications": [
            {"pid": safe(a.get_process_id), "name": safe(a.get_name)}
            for a in safe(desktop_apps, [])
            if a is not None
        ],
        "node_count": len(rows),
        "truncated": truncated,
        "nodes": rows,
    }


def main(argv=None):
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="command", required=True)

    p_enable = sub.add_parser("enable")
    p_enable.add_argument("--timeout", type=float, default=8.0)

    p_dump = sub.add_parser("dump")
    p_dump.add_argument("pid", type=int)
    p_dump.add_argument("output", type=Path)
    p_dump.add_argument("--wait", type=float, default=5.0)

    p_query = sub.add_parser("query")
    p_query.add_argument("pid", type=int)
    p_query.add_argument("kind")
    p_query.add_argument("--wait", type=float, default=3.0)

    args = parser.parse_args(argv)
    if args.command == "enable":
        print(enable_atspi_bus(timeout_secs=args.timeout))
        return 0

    if args.command == "dump":
        tree = collect_atspi_tree(args.pid, wait_secs=args.wait, include_text_bounds=True)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(tree, indent=2) + "\n")
        print(f"AT-SPI pid={args.pid} nodes={tree['node_count']} found={tree['found']} truncated={tree['truncated']}")
        return 0 if (tree["found"] and not tree["truncated"]) else 1

    if args.command == "query":
        tree = collect_atspi_tree(args.pid, wait_secs=args.wait, include_text_bounds=False)
        result = select_node(tree["nodes"], args.kind) if tree["found"] else {"found": False}
        result["truncated"] = bool(tree["truncated"])
        print(json.dumps(result))
        return 0 if result.get("found") else 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
