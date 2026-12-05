import re
from collections import defaultdict
from functools import lru_cache
from math import inf, isfinite

from parity_a11y import center_of, normalize_role, rect_contains_point, valid_bounds


PANEL_NAMES = {
    "tool set": "brushes", "tool": "toolsettings", "tool settings": "toolsettings",
    "tools": "toolbar", "brush size": "sizes", "color wheel": "color", "filters": "adjustments",
}
STRUCTURAL_ROLES = {"application", "frame", "window", "filler", "panel", "grouping", "scroll pane",
                    "list", "tablist", "tool bar", "redundant object", "viewport", "root pane"}
WIDGET_ROLES = {
    "button": "button", "togglebutton": "button", "menubutton": "button", "dropdown": "button",
    "checkbutton": "checkbox", "switch": "switch", "scale": "slider", "scrollbar": "scroll bar",
    "entry": "entry", "text": "entry", "spinbutton": "entry", "label": "label", "image": "icon",
    "inscription": "label", "builtinicon": "icon", "picture": "drawing", "drawingarea": "drawing", "glarea": "drawing", "separator": "separator",
    "capycolorwheel": "drawing", "capycolorwheelbutton": "button", "capypreviewrow": "button",
    "capyswiperow": "row", "capyswatch": "button", "capynavigatoroverview": "canvas",
    "capyhdrcolorscale": "slider", "capytoolbubble": "button",
    "capymanagedgradientpreview": "drawing", "capymanagedcolorpatch": "drawing", "capymanagedcolorpair": "drawing",
    "listboxrow": "row", "listitemwidget": "row", "colorbutton": "button",
}
LAYOUT_WIDGETS = {"window", "applicationwindow", "box", "overlay", "stack", "stackpage", "centerbox",
                  "grid", "fixed", "scrolledwindow", "viewport", "listbox", "listview", "gridview",
                  "paned", "popover", "popovermenu", "revealer", "headerbar", "windowhandle", "frame",
                  "adwbin", "adwbreakpointbin", "windowcontrols", "capydialogcontent", "layertilestrip",
                  "gizmo", "squeezer", "constraintlayout", "overlaylayoutchild",
                  "capywindow", "capywindowbar", "capypanelcolumns", "capypaneltabbar", "capybubblelayer",
                  "capysquircles", "tooltipwindow", "modelbuttonbox", "dropdowntitle", "listitembase", "popovercontent"}
PAINT_ROLES = {"text_run": "label", "toggle": "button", "menu_button": "button", "list_row": "row",
               "custom_drawing": "drawing", "segmented": "group"}
NAMES = {"hide layer": "visibility", "show layer": "visibility", "layer visibility": "visibility",
         "select layer without changing drawing target": "selected", "blend mode": "layer blend mode",
         "layer opacity": "opacity"}
IDS = {"layer-blend": "layer blend mode", "layer-blend-mode": "layer blend mode", "layer-opacity-slider": "opacity"}
SHORTCUT = re.compile(r"\s+\((?:(?:(?:ctrl|shift|alt|super)\+)*[\w.,+\-]+)(?:\s*/\s*(?:(?:ctrl|shift|alt|super)\+)*[\w.,+\-]+)*\)$", re.I)


def _name(value):
    return " ".join(str(value or "").split()).casefold()


def _panel(value):
    name = _name(value)
    return PANEL_NAMES.get(name, name)


def _raw_name(node):
    return node.get("name") or node.get("description") or ""


def _canonical(value, role):
    name = _name(value)
    if role in ("button", "tab", "checkbox"):
        name = SHORTCUT.sub("", name)
        if " · " in name:
            name = name.split(" · ", 1)[0]
    if role == "button" and name.startswith("switch to ") and name.endswith(" workspace"):
        name = name[10:-10]
    if role == "slider":
        name = name.removesuffix(" slider")
    if role == "row":
        name = name.removesuffix(" layer row")
    if role == "icon":
        name = name.removesuffix("-symbolic").removeprefix("layer-")
    return NAMES.get(name, name)


def _intersection(a, b):
    x=max(a[0], b[0])
    y=max(a[1], b[1])
    return [x, y, max(0, min(a[0]+a[2], b[0]+b[2])-x), max(0, min(a[1]+a[3], b[1]+b[3])-y)]


def _overlap(a, b):
    _, _, width, height = _intersection(a, b)
    return width * height


def _same_area(a, b):
    intersection = _overlap(a, b)
    return intersection / (a[2]*a[3] + b[2]*b[3] - intersection)


def _active(node, viewport):
    bounds = node.get("window_bounds")
    states = node.get("states") or []
    return (valid_bounds(bounds) and (not states or {"visible","showing"}.issubset(states))
            and (not viewport or _overlap(bounds, viewport) > 0))


def _text_style(item, evidence):
    if item.get("text"):
        if valid_bounds(evidence.get("text_bounds")):
            item["text_bounds"] = evidence["text_bounds"]
        for prop in ("font_family","font_sha256","font_size","font_weight","baseline"):
            value = evidence.get(prop)
            if value is not None and (isinstance(value,str) or isinstance(value,(int,float)) and isfinite(value)):
                item[prop] = value


def _elements(capture):
    meta, inv = capture.get("meta") or {}, capture.get("inventory") or {}
    size = capture.get("logical_size") or meta.get("logical_size") or inv.get("viewport")
    viewport = [0, 0, *size] if size else None
    all_nodes = (capture.get("a11y") or {}).get("nodes", [])
    all_paths = {tuple(n["path"]): n for n in all_nodes if "path" in n}
    observed_tooltip = inv.get("native_tooltip")
    popup_paths = {p for p,n in all_paths.items() if n.get("id")=="GtkTooltipWindow"} if "native_tooltip" in inv else set()
    nodes = []
    for node in all_nodes:
        path = tuple(node.get("path",[]))
        if popup_paths and any(path[:i] in popup_paths for i in range(len(path)+1)):
            continue
        if not _active(node, viewport):
            continue
        raw = node["window_bounds"]
        rect = _intersection(raw,viewport) if viewport else raw
        for i in range(len(path)):
            parent = all_paths.get(path[:i],{})
            clip = parent.get("window_bounds")
            if valid_bounds(clip) and (normalize_role(parent.get("role")) in ("scroll pane","list")
                                       or (parent.get("id") or "").startswith("workspace-group-")):
                rect = _intersection(rect, clip)
        if valid_bounds(rect):
            nodes.append(dict(node, window_bounds=rect, a11y_bounds=raw))
    widgets = inv.get("native_widgets", [])
    native_paths = {tuple(w["path"]): w for w in widgets if "path" in w}
    native_tooltip_paths = {p for p,w in native_paths.items() if w["kind"]=="GtkTooltipWindow"} if "native_tooltip" in inv else set()
    brush_labels = defaultdict(set)
    option_components = set()
    number_titles = defaultdict(set)
    toolbar_components = {}
    for path, widget in native_paths.items():
        if "panel-control-row" in widget.get("classes",[]) and native_paths.get(path[:-1],{}).get("kind")=="CapyToolbarComponent":
            option_components.add(path[:-1])
        if widget["kind"]=="GtkScale" and (m := re.fullmatch(r"component-slider-(\d+)",widget.get("id") or "")):
            for depth in range(len(path)-1,-1,-1):
                if native_paths.get(path[:depth],{}).get("kind")=="CapyToolbarComponent":
                    toolbar_components[path[:depth]]=m[1]
                    break
        if widget["kind"]=="GtkLabel" and widget.get("label"):
            if "number-title" in widget.get("classes", []):
                ancestor = next((path[:i] for i in range(len(path)-1,-1,-1)
                                 if native_paths.get(path[:i],{}).get("kind")=="CapyNumberControl"), None)
                if ancestor is not None:
                    number_titles[ancestor].add(widget["label"])
            for depth in range(len(path)-1,-1,-1):
                ancestor = native_paths.get(path[:depth], {})
                if ancestor.get("kind")=="GtkButton" and "brush-choice" in ancestor.get("classes",[]):
                    brush_labels[path[:depth]].add(widget["label"])
                    break
    panels = {}
    for docs in (meta.get("panels") or {}, inv.get("panels") or {}):
        for key, item in docs.items():
            rect = item.get("rect") if isinstance(item, dict) else item
            if valid_bounds(rect):
                panels[_panel(key)] = rect
    for node in nodes:
        if (node.get("id") or "").startswith("workspace-group-") and node["window_bounds"] not in panels.values():
            panels.setdefault(_panel(node["name"]), node["window_bounds"])
    header = meta.get("header_rect") or (inv.get("header") or {}).get("rect")
    paths = {tuple(n["path"]): n for n in nodes if "path" in n}
    panel_paths = {}
    if not widgets and viewport and any((n.get("attributes") or {}).get("toolkit") == "GTK" for n in nodes):
        groups = defaultdict(list)
        for path, node in paths.items():
            outer = next((path[:i] for i in range(1, len(path)+1) if path[:i] in paths
                          and paths[path[:i]]["window_bounds"] != viewport), None)
            if outer and paths[outer]["role"] == "panel":
                groups[outer].append(node)
        signatures = {
            "toolbar": {"eraser", "eyedropper"}, "commands": {"save", "undo", "redo"},
            "brushes": {"tool set", "g-pen"}, "toolsettings": {"tool", "edit brush size"},
            "properties": {"properties", "add filter"}, "navigator": {"navigator", "flip view horizontally"},
            "color": {"foreground color", "background color"}, "layers": {"layers", "layer blend mode"},
            "adjustments": {"search filters", "all filters"},
            "histogram": {"histogram", "log counts", "shadows"},
        }
        for path, members in groups.items():
            names = {_canonical(v,"button") for n in members for v in (n.get("name"), n.get("description"))}
            if not header and {"workspace options", "settings"} <= names:
                header = paths[path]["window_bounds"]
            candidates = [key for key, markers in signatures.items() if markers <= names]
            rect = paths[path]["window_bounds"]
            if "commands" in candidates and rect[2] > 4*rect[3]:
                candidates = ["commands"]
            if len(candidates)==1:
                panels = {key: r for key, r in panels.items() if r != rect or key == candidates[0]}
                panels[candidates[0]] = rect
    for path, node in paths.items():
        same = [name for name, rect in panels.items() if list(rect)==node["window_bounds"]]
        if same and normalize_role(node["role"])=="panel":
            panel_paths[path]=same[0]
    if not valid_bounds(header):
        header = next((n["window_bounds"] for n in nodes if n.get("id") == "title-bar"), None)
    measured_header = header
    if not header:
        pills = [n["window_bounds"] for n in nodes if _name(n.get("description")).endswith(" workspace")
                 and _name(n.get("description")).startswith("switch to ")]
        if pills and size:
            header = [0, 0, size[0], max(b[1]+b[3] for b in pills)]

    def scope(rect, explicit=None):
        if explicit:
            return _panel(explicit)
        candidates = [(r[2]*r[3], name) for name, r in panels.items() if rect_contains_point(r,center_of(rect))]
        if candidates:
            return min(candidates)[1]
        return "header" if valid_bounds(header) and rect_contains_point(header, center_of(rect)) else "workspace"

    result = []
    def add(role, name, rect, source, owner=None, path=None, text=None, text_rect=None):
        if not valid_bounds(rect) or viewport and not _overlap(rect, viewport):
            return None
        area = owner or scope(rect)
        record = dict(scope=area, role=role, name=_canonical(name, role) or "(unnamed)", bounds=list(rect), source=source)
        if path is not None:
            record["path"] = list(path)
        if text:
            record["text"] = text
            if valid_bounds(text_rect):
                record["text_bounds"] = list(text_rect)
        if source == "a11y":
            record["a11y_bounds"] = list(rect)
        result.append(record)
        return record

    tooltip = None
    if observed_tooltip and observed_tooltip.get("text"):
        title = observed_tooltip["text"]
        tooltip = add("tooltip",title,observed_tooltip.get("rect"),"popup","workspace",text=title,
                      text_rect=observed_tooltip.get("label_rect"))
        if tooltip and len(popup_paths)==1:
            tooltip["popup_local_accessible_bounds"] = all_paths[next(iter(popup_paths))].get("window_bounds")
    add("group", "header", measured_header, "layout", "header")
    work = inv.get("work_area") or meta.get("work_area")
    canvas = add("canvas", "Drawing canvas", work, "work_area", "workspace")
    if canvas and viewport:
        x, y, w, h = _intersection(work,viewport)
        width,height = viewport[2:]
        for edge,rect in (("top",[0,0,width,y]),("bottom",[0,y+h,width,height-y-h]),
                          ("left",[0,y,x,h]),("right",[x+w,y,width-x-w,h])):
            add("chrome",edge,rect,"viewport","workspace")
    canvas_widget = next((w for w in widgets if w.get("id") == "drawing-canvas"), None)
    if canvas and canvas_widget:
        canvas["allocation_bounds"] = canvas_widget["rect"]
    canvas_nodes = [n for n in nodes if n.get("id") == "drawing-canvas"]
    if not canvas_nodes and canvas_widget:
        images = [n for n in nodes if n["role"]=="image" and n["a11y_bounds"] == canvas_widget["rect"]]
        if len(images)==1:
            canvas_nodes = images
    if canvas_nodes:
        if canvas is None:
            canvas = add("canvas", "Canvas host", canvas_nodes[0]["window_bounds"], "a11y", "workspace")
        canvas["a11y_bounds"] = canvas_nodes[0]["a11y_bounds"]
        canvas["accessible_role"] = canvas_nodes[0]["role"]
    elif not canvas and canvas_widget:
        add("canvas", "Canvas host", canvas_widget["rect"], "native", "workspace")
    for rect in inv.get("rail_separators", []):
        add("separator","",rect,"inventory","workspace")
    for owner, rect in panels.items():
        add("panel", owner, rect, "panel", owner)
    switcher = (inv.get("header") or {}).get("workspace_switcher") or meta.get("workspace_switcher_rect")
    add("group", "workspace switcher", switcher, "paint", "header")

    def descendants(path):
        return [n for p,n in paths.items() if len(p)>len(path) and p[:len(path)]==path]

    @lru_cache(None)
    def relative_slider_label(path):
        for length in range(len(path)-1, 0, -1):
            branch = descendants(path[:length])
            if sum(normalize_role(n["role"]) == "slider" for n in branch)>1:
                break
            for child in branch:
                desc = _name(child.get("description"))
                if desc.startswith("edit "):
                    return desc.removeprefix("edit ")
        return ""

    controls = {}
    for n in nodes:
        if n in canvas_nodes:
            continue
        raw = normalize_role(n.get("role"))
        name = _raw_name(n)
        rect, path = n["window_bounds"], tuple(n.get("path", []))
        nid = n.get("id") or ""
        owner = next((panel_paths[path[:i]] for i in range(len(path),0,-1) if path[:i] in panel_paths), None) or scope(rect)
        if owner in panels and not _overlap(rect, panels[owner]):
            continue
        if raw in STRUCTURAL_ROLES or raw in ("label","static","image"):
            continue
        role = {"combobox":"button","text":"entry","spin button":"entry","tool tip":"tooltip"}.get(raw,raw)
        if role=="tooltip":
            owner="workspace"
        tab_strip = any(normalize_role(paths[path[:i]]["role"])=="scroll pane"
                        and paths[path[:i]]["window_bounds"][3] == rect[3]
                        for i in range(1,len(path)) if path[:i] in paths)
        if role=="button" and tab_strip and not n.get("name") and n.get("description"):
            role = "tab"
        if nid.startswith("panel-tab-"):
            role = "tab"
        if role=="button" and name=="Color wheel":
            role = "drawing"
        if owner=="toolbar" and role=="button":
            choice = SHORTCUT.sub("",_name(name)).split(" · ")
            if len(choice)==2 and choice[0] in {"paint","linear","line","straight"}:
                name=choice[1].split(" / ")[0]
        if role=="button" and _name(n.get("description"))=="zoom" and "%" in name:
            name = "Zoom"
        if role=="button" and _name(n.get("description")).startswith("edit ") and re.match(r"^[+−-]?\d", _name(n.get("name"))):
            role, name = "entry", n["description"]
        if owner=="layers" and role=="entry" and _name(name)=="edit layer opacity":
            name="Edit opacity"
        if role=="button" and not name and nid.startswith("group-grip-"):
            name="Move all tabs"
        if not name and role=="slider":
            name = relative_slider_label(path)
            if not name and owner=="layers" and sum(normalize_role(other["role"])=="slider" and scope(other["window_bounds"])=="layers" for other in nodes)==1:
                name = "opacity"
        if not name:
            child_labels = {a["name"] for a in descendants(path) if normalize_role(a["role"])=="label" and a.get("name")}
            if not child_labels and role=="button":
                child_labels = {a["name"] for p,a in all_paths.items() if len(p)>len(path) and p[:len(path)]==path
                                and normalize_role(a["role"])=="label" and a.get("name") and _active(a,viewport)}
            name = next(iter(child_labels)) if len(child_labels)==1 else ""
        name = IDS.get(nid, name or nid)
        if not name and not role:
            continue
        ancestor = next((controls[path[:i]] for i in range(len(path)-1,-1,-1) if path[:i] in controls), None)
        if (ancestor and ancestor["role"]==role and ancestor["name"]==_canonical(name,role)
                and _same_area(rect,ancestor["bounds"]) >= .97):
            controls[path] = ancestor
            continue
        record = add(role,name,rect,"a11y",owner,path)
        if record:
            controls[path]=record
            record["a11y_bounds"] = n["a11y_bounds"]
            record["accessible_name"] = n.get("name") or ""
            record["accessible_role"] = n.get("role") or ""
            record["accessible_id"] = nid
            record["accessible_description"] = n.get("description") or ""
            if m := re.fullmatch(r"tile-[a-z0-9:-]+-(\d+)", nid):
                record["slot_id"] = m[1]
            if role=="slider" and (m := re.fullmatch(r"toolbar-[a-z-]+-(\d+)-slider",nid)):
                record["slot_id"] = m[1]
            if role=="tooltip" or nid.startswith(("workspace-switch-builtin:", "application-menu-", "panel-tab-", "drawing-tab-")):
                record["text"] = n.get("name") or ""

    image_parents = {}
    for n in nodes:
        if n in canvas_nodes:
            continue
        role = normalize_role(n.get("role"))
        if role not in ("label","static","image"):
            continue
        name = n.get("name") or n.get("text")
        path = tuple(n.get("path",[]))
        rect = n["window_bounds"]
        parent = next((controls[path[:i]] for i in range(len(path)-1,-1,-1) if path[:i] in controls), None)
        if role=="image" and _name(name or n.get("description")) == "drag to move panel":
            item = add("button", "Move all tabs", rect, "a11y", path=path)
            if item:
                item["accessible_role"] = n["role"]
            continue
        if role!="image" and name and parent and ("text" not in parent or parent["text"]==name) and (
                parent["name"]==_canonical(name,parent["role"]) or parent.get("accessible_id")=="canvas-view-info"
                or parent["scope"]=="workspace" and parent["name"]=="zoom" and "%" in name):
            parent["text"] = name
            ink = n.get("text_bounds")
            if valid_bounds(ink) and valid_bounds(_intersection(ink,rect)):
                parent["text_bounds"] = _intersection(ink,rect)
            else:
                parent["text_bounds"] = rect
        elif name or role=="image":
            ink = n.get("text_bounds")
            item = add("icon" if role=="image" else "label",name, rect, "a11y",path=path,
                       text=name if role!="image" else None, text_rect=_intersection(ink,rect) if valid_bounds(ink) else None)
            if item:
                item["a11y_bounds"] = n["a11y_bounds"]
                if role=="image" and parent:
                    image_parents[id(item)] = parent

    def visual(role, name, rect, owner, source, path=None, text=None, widget_id=None, native_parent=None, icon_button=False):
        if not valid_bounds(rect):
            return
        key = _canonical(name,role)
        if role == "label" and text:
            tips = [item for item in result if item["role"]=="tooltip" and item.get("text")==text
                    and _overlap(rect,item["bounds"])>=rect[2]*rect[3]*.95]
            if len(tips)==1:
                tips[0]["text_bounds"] = list(rect)
                return tips[0]
            parents = [item for item in result if item["scope"] == owner and item["role"] in ("button","tab","entry","row")
                       and (item["name"] == _canonical(text,item["role"]) or item.get("text")==text) and _overlap(rect,item["bounds"]) >= rect[2]*rect[3]*.80]
            if len(parents)==1:
                parents[0]["text"] = text
                parents[0]["text_bounds"] = list(rect)
                return parents[0]
        candidates = []
        for item in result:
            compatible_role = item["role"]==role or owner=="brushes" and {item["role"],role}=={"button","row"}
            if (role=="drawing" and source=="inventory" and not key and item["role"]=="canvas"
                    and item.get("accessible_id")=="navigator-overview" and item["bounds"]==rect):
                compatible_role = True
            if item["scope"]!=owner or not compatible_role:
                continue
            if item["source"]!="a11y" and not (source=="display" and role=="label" and key==item["name"]):
                continue
            score = _same_area(rect,item["bounds"])
            image_owner = image_parents.get(id(item))
            if image_owner is not None and native_parent is not None and image_owner is not native_parent:
                continue
            if image_owner is not None and native_parent is image_owner:
                ax, ay, aw, ah = item["a11y_bounds"]
                ox, oy = image_owner["a11y_bounds"][:2]
                nx, ny = image_owner["bounds"][:2]
                score = max(score, _same_area(rect,[ax-ox+nx,ay-oy+ny,aw,ah]))
            def equivalent(value):
                return _canonical(value,role).replace("-"," ").rstrip("….")
            observed = {equivalent(item.get(field)) for field in ("name","accessible_name","accessible_description","accessible_id")}
            named = bool(key) and equivalent(key) in observed
            slot = widget_id and widget_id == item.get("accessible_id")
            if named and owner=="brushes" and {role,item["role"]}=={"row","button"} and rect[:3]==item["bounds"][:3]:
                score = 1.
            paint_value = (role=="slider" and re.match(r"^[+−-]?\d",key)
                           or source=="inventory" and (item.get("slot_id") or icon_button) and role=="button")
            if ((named or slot) and score>=.35) or (score>=.85 and (not key or name==widget_id or item["name"]=="(unnamed)" or paint_value)):
                candidates.append(((bool(slot),named,score), item))
        candidates.sort(key=lambda x: x[0], reverse=True)
        if candidates and (len(candidates)==1 or candidates[0][0]>candidates[1][0]):
            item = candidates[0][1]
            item["source"] += "+"+source
            if name:
                item["paint_name"] = name
            item["bounds"] = list(rect)
            if key and item["name"]=="(unnamed)":
                item["name"]=key
            if text:
                item["text"]=text
            return item
        return add(role, name, rect, source, owner,path,text)

    for panel, data in (inv.get("panels") or {}).items():
        if not isinstance(data,dict):
            continue
        elements = data.get("elements",[])
        icons = [(e["rect"],_canonical(e.get("text"),"icon")) for e in elements if e["kind"]=="icon"]
        for element in elements:
            kind, rect, value = element["kind"],element["rect"],element.get("text") or ""
            role = PAINT_ROLES.get(kind,kind)
            rect = element.get("visible_rect") or rect
            if valid_bounds(data.get("rect")):
                rect = _intersection(rect,data["rect"])
            if kind=="toggle" and not value and valid_bounds(rect):
                controls = [e for e in result if e["scope"]==_panel(panel) and e["role"] in ("button","checkbox")
                            and _same_area(e["bounds"],rect)>=.97 and e["source"]=="a11y"]
                if len(controls)==1 and controls[0]["role"]=="checkbox":
                    role = "checkbox"
            if role=="slider" and valid_bounds(rect):
                tracks = [e for e in result if e["role"]=="slider" and e.get("slot_id") and e["scope"]==_panel(panel)
                          and _overlap(rect,e["bounds"])>=e["bounds"][2]*e["bounds"][3]*.99]
                if len(tracks)==1:
                    track=tracks[0]
                    group=add("group",track["name"],rect,"inventory",_panel(panel))
                    if group:
                        group["slot_id"]=track["slot_id"]
                    continue
            icon_button = role=="button" and value and any(
                asset==_canonical(value,"icon") and _overlap(element["rect"],box)>=box[2]*box[3]*.99 for box,asset in icons)
            item = visual(role,value,rect,_panel(panel),"inventory",text=value if role=="label" else None,icon_button=icon_button)
            if item is not None:
                _text_style(item,element)

    native_observations = {}
    native_controls = {}
    native_paint_parents = {}
    for widget in widgets:
        if widget is canvas_widget:
            continue
        rect = widget.get("rect")
        if not valid_bounds(rect):
            continue
        if "visible_rect" in widget and not valid_bounds(widget["visible_rect"]):
            continue
        path = tuple(widget.get("path", ()))
        if native_tooltip_paths and any(path[:i] in native_tooltip_paths for i in range(len(path)+1)):
            if not observed_tooltip:
                continue
            if (widget["kind"]=="GtkLabel" and widget.get("label")==observed_tooltip.get("text")
                    and (widget.get("visible_rect") or rect)==observed_tooltip.get("label_rect") and tooltip):
                _text_style(tooltip,widget)
                continue
        parent = native_paths.get(path[:-1], {}) if path else {}
        if path in toolbar_components:
            slot=toolbar_components[path]
            rect=widget.get("visible_rect") or rect
            group=add("group","Slider "+slot,rect,"native",scope(rect,widget.get("panel")),path)
            if group:
                group["slot_id"]=slot
            continue
        if (widget["kind"]=="GtkToggleButton" and parent.get("kind") in {"GtkMenuButton","GtkDropDown"}
                and not widget.get("id") and rect==parent.get("rect")):
            continue
        if (widget["kind"]=="CapyPreviewRow" and parent.get("kind")=="GtkButton"
                and "brush-choice" in parent.get("classes", [])):
            continue
        if widget["kind"] in ("AdwDialogHost","LayerDockSurface") and viewport and rect==viewport and canvas:
            continue
        if widget["kind"]=="CapyFillGesture":
            if "paint_rect" not in widget:
                add("observation","Fill gesture paint bounds",rect,"unmeasured paint","workspace")
                continue
            if not valid_bounds(widget["paint_rect"]):
                continue
            rect = widget["paint_rect"]
        kind = _name(widget.get("kind")).removeprefix("gtk")
        classes = widget.get("classes") or []
        if (kind=="box" and parent.get("kind")=="LayerDockSurface" and "drag-immediate" in classes
                and widget.get("tooltip")=="Resize dock"):
            add("separator","Resize dock",widget.get("visible_rect") or rect,"native","workspace",path)
            continue
        if kind in LAYOUT_WIDGETS or "workspace-switcher" in classes:
            continue
        role = WIDGET_ROLES.get(kind,kind)
        value = widget.get("icon") if role=="icon" else widget.get("label")
        name = value or widget.get("accessible_name") or widget.get("tooltip") or widget.get("id") or ""
        if kind=="capynumbercontrol" and len(number_titles.get(path, ()))==1:
            name = next(iter(number_titles[path]))
        if kind=="scale" and not name:
            number = next((native_paths[path[:i]] for i in range(len(path)-1,-1,-1)
                           if native_paths.get(path[:i],{}).get("kind")=="CapyNumberControl"), {})
            if "number-inline" in number.get("classes", []):
                name = number.get("tooltip")
        if kind=="capycolorwheel":
            name = "Color wheel"
            if valid_bounds(widget.get("paint_rect")):
                rect = widget["paint_rect"]
        if role == "button":
            if len(brush_labels.get(path, ())) == 1:
                name = next(iter(brush_labels[path]))
            if ("panel-tab" in classes or (widget.get("visible_rect") or rect) in (inv.get("tabs") or {}).values()
                    and any(native_paths.get(path[:i],{}).get("kind")=="CapyPanelTabBar" for i in range(len(path)))):
                role = "tab"
        if role=="button" and _name(widget.get("tooltip")).startswith("edit ") and (re.match(r"^[+−-]?\d", _name(value)) or "number-value" in classes):
            role,name="entry",widget["tooltip"]
            if _panel(widget.get("panel"))=="layers" and _name(name)=="edit layer opacity":
                name="Edit opacity"
        owner=scope(widget.get("visible_rect") or rect,widget.get("panel"))
        if valid_bounds(widget.get("visible_rect")):
            rect=_intersection(rect,widget["visible_rect"])
        if widget.get("id") and str(widget["id"]).startswith("workspace-switch-"):
            for node in nodes:
                if _name(node.get("description")) == _name(widget.get("tooltip")) and node.get("name") and node.get("description"):
                    name=node["name"]
                    break
        native_parent = next((native_controls[path[:i]] for i in range(len(path)-1,-1,-1) if path[:i] in native_controls), None) if role in ("icon","drawing") else None
        item = visual(role,name,rect,owner,"native",widget.get("path"),value if role=="label" else None,widget.get("id"),native_parent)
        if item is not None:
            if "path" in widget:
                native_observations[path] = item
            if native_parent is not None:
                native_paint_parents[id(item)] = native_parent
            if role in ("button","tab","row","entry","slider","checkbox"):
                native_controls[path] = item
            if widget.get("id"):
                item["native_id"] = widget["id"]
            if m := re.fullmatch(r"(?:tile|component-slider)-(\d+)", widget.get("id") or ""):
                item["slot_id"] = m[1]
            if valid_bounds(widget.get("paint_rect")):
                item["allocation_bounds"] = widget["rect"]
            _text_style(item,widget)
            if valid_bounds(widget.get("paint_rect")) and role=="icon":
                item["bounds"] = _intersection(widget["paint_rect"], widget.get("visible_rect") or widget["rect"])
            if widget.get("visible_rect") and widget["visible_rect"]!=rect:
                item["visible_bounds"]=widget["visible_rect"]

    represented = set()
    for path, item in native_observations.items():
        widget = native_paths[path]
        kind, classes = widget["kind"], widget.get("classes", [])
        parent = native_paths.get(path[:-1], {})
        child_role = None
        direct = False
        if kind=="GtkButton" and "toolbar-divider" in classes:
            child_role, direct = "separator", True
        elif kind=="CapyNumberControl" and "number-inline" in classes:
            child_role = "slider"
        elif kind=="CapySwipeRow" and parent.get("kind")=="GtkListItemWidget":
            enclosing = native_observations.get(path[:-1],{})
            if enclosing.get("role")=="row" and enclosing["bounds"]==item["bounds"] and enclosing is not item:
                child_role = "enclosing row"
        elif kind=="GtkListItemWidget" and parent.get("kind")=="GtkStack":
            ancestors = [native_paths.get(path[:-i],{}).get("kind") for i in range(1,5)]
            if ancestors==["GtkStack","GtkBox","GtkToggleButton","GtkDropDown"]:
                child_role = "dropdown"
        elif kind=="CapyLayerFooter" or path in option_components and path not in toolbar_components:
            child_role = "panel"
        if child_role is None:
            continue
        if child_role=="enclosing row":
            owner = enclosing
        elif child_role=="dropdown":
            owner = native_observations.get(path[:-4])
        else:
            children = [other for branch,other in native_observations.items()
                        if len(branch)>len(path) and branch[:len(path)]==path and other is not item and
                           (not direct or len(branch)==len(path)+1)]
            owners = [child for child in children if child["role"]==child_role]
            if child_role=="panel" and children:
                owners = [e for e in result if e["role"]=="panel" and e["scope"]==item["scope"]]
            if not owners or child_role=="slider" and not any(c["role"]=="entry" for c in children):
                continue
            owner = owners[0] if len(owners)==1 else None
        if owner and owner is not item:
            owner.setdefault("native_wrappers",[]).append({
                "kind":kind, "role":item["role"], "bounds":item["bounds"], "source":item["source"],
                **{k:item[k] for k in ("native_id","accessible_name","a11y_bounds") if item.get(k)}})
            represented.add(id(item))

    for run in inv.get("text_runs", []):
        rect = run.get("rect")
        if valid_bounds(rect) and run.get("text"):
            item = visual("label", run["text"], rect, scope(rect), "display", text=run["text"])
            if item:
                item["text_bounds"] = list(rect)
                _text_style(item, run)

    controls = [e for e in result if e["role"] in ("button","checkbox","radio button","tab","entry","slider","row")]
    retained = []
    for item in result:
        if item["role"] not in ("icon","drawing") or item.get("a11y_bounds") and item["role"]=="drawing":
            retained.append(item)
            continue
        rect = item["bounds"]
        ancestor = native_paint_parents.get(id(item))
        if ancestor is not None and _overlap(rect,ancestor["bounds"])>=rect[2]*rect[3]*.97:
            ancestor.setdefault("paint_parts",[]).append(item)
            continue
        owners = [e for e in controls if e["scope"]==item["scope"] and _overlap(rect,e["bounds"])>=rect[2]*rect[3]*.97]
        owners.sort(key=lambda e: e["bounds"][2]*e["bounds"][3])
        if owners and (len(owners)==1 or owners[0]["bounds"]!=owners[1]["bounds"]):
            owners[0].setdefault("paint_parts",[]).append(item)
        else:
            retained.append(item)
    rows = [e for e in retained if e["role"]=="row" and e["name"]!="(unnamed)"]
    for item in retained:
        if item["role"] in ("row", "panel", "group"):
            continue
        possible = [r for r in rows if r["scope"]==item["scope"] and _overlap(r["bounds"],item["bounds"])>=item["bounds"][2]*item["bounds"][3]*.95]
        if len(possible)==1:
            item["context"] = "row " + possible[0]["name"]
    return [item for item in retained if id(item) not in represented]


def _ordered_matches(left, right):
    sortkey = lambda e: (e["bounds"][1], e["bounds"][0], e.get("path",[]))
    left, right = sorted(left,key=sortkey), sorted(right,key=sortkey)
    if len(left)>len(right):
        return [(b,a) for a,b in _ordered_matches(right,left)]
    if len(left)==len(right):
        return list(zip(left,right))
    costs = [0.] * (len(right) + 1)
    choices = []
    for elem in reversed(left):
        next_costs = [inf] * len(costs)
        choice = bytearray(len(right))
        ax, ay = center_of(elem["bounds"])
        for j in reversed(range(len(right))):
            bx, by = center_of(right[j]["bounds"])
            joined = (ax-bx)**2 + (ay-by)**2 + costs[j+1]
            choice[j] = joined <= next_costs[j+1]
            next_costs[j] = min(joined, next_costs[j+1])
        choices.append(choice)
        costs = next_costs
    pairs = []
    i = 0
    for j,item in enumerate(right):
        if i<len(left) and choices[-1-i][j]:
            pairs.append((left[i],item))
            i+=1
        else:
            pairs.append((None,item))
    return pairs


def _alias_target(gtk, gpu):
    if gtk["scope"] != gpu["scope"] or gtk.get("context") != gpu.get("context"):
        return False
    left, right = gtk["role"], gpu["role"]
    if left=="separator" and right=="separator":
        return (gtk["scope"]=="workspace" and gtk["source"]=="native" and gtk["name"]=="resize dock"
                and re.fullmatch(r"divider-\d+",gpu.get("accessible_id","")) is not None
                and all(abs(a-b)<=1 for a,b in zip(gtk["bounds"],gpu["bounds"])))
    if _same_area(gtk["bounds"],gpu["bounds"]) < .85:
        return False
    if left=="capynumbercontrol" and right=="slider":
        return gpu["source"]=="inventory" and gtk["name"]==gpu["name"]!="(unnamed)"
    if left=="label" and right=="tab":
        return (gtk["scope"]=="header" and gtk.get("native_id")=="single-document-title"
                and re.fullmatch(r"drawing-tab-\d+",gpu.get("accessible_id","")) is not None
                and _canonical(gtk["name"],"tab")==gpu["name"])
    if left=="row" and right=="button":
        return gtk["scope"]=="layers" and gtk["name"]==gpu["name"]!="(unnamed)"
    return (left==right=="drawing" and gtk["scope"]=="histogram" and gtk.get("native_id")=="histogram-chart"
            and gpu["source"]=="inventory" and gpu["name"]=="(unnamed)")


def _unique_matches(left, right, compatible):
    candidates, origins = defaultdict(list), defaultdict(list)
    for a in left:
        for b in right:
            if compatible(a,b):
                candidates[id(a)].append(b)
                origins[id(b)].append(a)
    matched = set()
    for a in left:
        peers = candidates[id(a)]
        b = peers[0] if len(peers)==1 and len(origins[id(peers[0])])==1 else None
        if b is not None:
            matched.add(id(b))
        yield a,b
    for b in right:
        if id(b) not in matched:
            yield None,b


def _same_rule(a, b):
    ax,ay,aw,ah = a["bounds"]
    bx,by,bw,bh = b["bounds"]
    return (aw>ah)==(bw>bh) and max(abs(ax-bx),abs(ay-by),abs(ax+aw-bx-bw),abs(ay+ah-by-bh))<=2


def _match_remaining_aliases(rows):
    left = [row for row in rows if row["gpu"] is None]
    right = [row for row in rows if row["gtk"] is None]
    paired = set()
    for gtk,gpu in _unique_matches(left,right,lambda a,b: _alias_target(a["gtk"],b["gpu"])):
        if gtk and gpu:
            gpu["gtk"] = gtk["gtk"]
            gpu["text"] = gpu["text"] or gtk["text"]
            paired.add(id(gtk))
    glyphs = [row for row in right if not row["gtk"] and row["role"]=="button"
              and row["gpu"]["source"]=="inventory" and row["gpu"]["name"].endswith("-symbolic")]
    controls = [row for row in rows if row["role"]=="button" and row["gtk"] and row["gpu"]
                and row["gpu"]["source"]=="a11y"]
    def same_icon_button(glyph, control):
        ink, native, mounted = glyph["gpu"], control["gtk"], control["gpu"]
        return (ink["scope"]==mounted["scope"] and ink.get("context")==mounted.get("context")
                and _same_area(ink["bounds"],mounted["bounds"])>=.94 and
                any(part["role"]=="icon" and part["name"]==_canonical(ink["name"],"icon")
                    for part in native.get("paint_parts",[])))
    for glyph,control in _unique_matches(glyphs,controls,same_icon_button):
        if glyph and control:
            mounted,paint = control["gpu"],glyph["gpu"]
            mounted.update(bounds=paint["bounds"],source="a11y+inventory",paint_name=paint["name"])
            paired.add(id(glyph))
    return [row for row in rows if id(row) not in paired]


def match_elements(gtk_capture, gpu_capture):
    groups = defaultdict(lambda: ([],[]))
    sides = [_elements(capture) for capture in (gtk_capture,gpu_capture)]
    identities = []
    for items in sides:
        by_id = defaultdict(list)
        for item in items:
            keys = {("id",item[field]) for field in ("native_id","accessible_id") if item.get(field)}
            if "slot_id" in item:
                keys.add(("tile",item["slot_id"]))
            for key in keys:
                by_id[(item["scope"],item.get("context",""),item["role"],key)].append(item)
        identities.append(by_id)
    proposed = [defaultdict(dict),defaultdict(dict)]
    for key in identities[0].keys() & identities[1].keys():
        left,right = identities[0][key],identities[1][key]
        if len(left)==len(right)==1:
            l,r=left[0],right[0]
            proposed[0][id(l)][id(r)] = r
            proposed[1][id(r)][id(l)] = l
    partners = {}
    for left_id, candidates in proposed[0].items():
        if len(candidates)==1:
            peer = next(iter(candidates.values()))
            if len(proposed[1][id(peer)])==1:
                partners[left_id] = peer
    for side,items in enumerate(sides):
        for item in items:
            if id(item) in partners:
                item["name"] = partners[id(item)]["name"]
            groups[(item["scope"], item.get("context",""), item["role"], item["name"])][side].append(item)
    rows=[]
    for (scope,context,role,name),(left,right) in sorted(groups.items()):
        linked = [(l,partners[id(l)]) for l in left if id(l) in partners]
        left_ids = {id(l) for l,r in linked}
        right_ids = {id(r) for l,r in linked}
        remaining = ([l for l in left if id(l) not in left_ids], [r for r in right if id(r) not in right_ids])
        pairs = linked + (list(_unique_matches(*remaining,_same_rule)) if (role,name)==("separator","(unnamed)")
                          else _ordered_matches(*remaining))
        pairs.sort(key=lambda r: ((r[0] or r[1])["bounds"][1],(r[0] or r[1])["bounds"][0]))
        for index,(gtk,gpu) in enumerate(pairs,1):
            uid = "/".join(str(v).replace("%","%25").replace("/","%2F").replace("#","%23") for v in (scope,context,role,name) if v)
            if len(pairs)>1:
                uid += f"#{index}"
            row = dict(id=uid, role=role, gtk=gtk, gpu=gpu,
                       text=any(e and e.get("text") for e in (gtk,gpu)))
            if any(e and e["source"]=="work_area" for e in (gtk,gpu)):
                row["geometry_only"] = True
            rows.append(row)
            if scope=="toolbar" and role=="button":
                glyphs = defaultdict(lambda: ([],[]))
                for side, parent in enumerate((gtk,gpu)):
                    parts = [p for p in (parent or {}).get("paint_parts",[]) if p["role"]=="icon"]
                    anonymous = [p for p in parts if p["name"]=="(unnamed)"]
                    anonymous.sort(key=lambda p:p.get("path",[]))
                    overlay = (len(anonymous)==2 and all(p.get("path") for p in anonymous)
                               and anonymous[0]["path"][:-1]==anonymous[1]["path"][:-1])
                    for part in parts:
                        kind = "main glyph"
                        if part["name"] in ("tool-group","layer-tool-group-symbolic") or overlay and part is anonymous[-1]:
                            kind = "group badge"
                        glyphs[kind][side].append(part)
                for kind, (a,b) in sorted(glyphs.items()):
                    parts = _ordered_matches(a,b)
                    for number, (l,r) in enumerate(parts,1):
                        child = f"{uid}/icon/{kind}" + (f"#{number}" if len(parts)>1 else "")
                        rows.append(dict(id=child,role="icon",gtk=l,gpu=r,text=False))
    return _match_remaining_aliases(rows)
